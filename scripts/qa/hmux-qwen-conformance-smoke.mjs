// Set DURE_QA_HMUX_RUNTIME, DURE_QA_HMUX_BIN and DURE_QA_QWEN_BIN to the
// three programs. Set DURE_QA_QWEN_VERSION=0.24.0 for the compatibility run.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { promisify } from "node:util";
import { cargoArtifact, checkSubmittedMessages, run } from "./managed-provider-fixture.mjs";
import { prepareQwenExtension } from "../../crates/dure-app/resources/managed-qwen-extension.mjs";

const execute = promisify(execFile);
const repository = fs.realpathSync(new URL("../..", import.meta.url));
const root = path.join(fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT), "qwen");
const home = path.join(root, "home");
const workspace = path.join(root, "workspace");
const profile = path.join(home, ".qwen");
fs.mkdirSync(profile, { recursive: true, mode: 0o700 });
fs.mkdirSync(workspace, { recursive: true, mode: 0o700 });
const runtime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
const cli = fs.realpathSync(process.env.DURE_QA_HMUX_BIN);
const qwen = fs.realpathSync(process.env.DURE_QA_QWEN_BIN);
const evidencePath = process.env.DURE_QA_QWEN_EVIDENCE ?? `/tmp/dure-qwen-conformance-${process.pid}.json`;
const evidence = { cases: [], modelRequests: [], binaries: {} };
for (const [name, executable] of Object.entries({ runtime, cli, qwen })) {
  evidence.binaries[name] = { executable, sha256: createHash("sha256").update(fs.readFileSync(executable)).digest("hex") };
}
const eventsPath = path.join(root, "events.jsonl");
const observer = path.join(root, "observe.cjs");
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;
// Independently observe public hooks while the product reporter updates Host state.
fs.writeFileSync(observer, `const fs = require('node:fs');
const event = JSON.parse(fs.readFileSync(0, 'utf8'));
fs.appendFileSync(${JSON.stringify(eventsPath)}, JSON.stringify(event) + '\\n');
process.stdout.write('{}');
`);
const settings = {
  $version: 4,
  ui: { enableFollowupSuggestions: false },
  memory: { enableManagedAutoMemory: false, enableManagedAutoDream: false },
  security: { folderTrust: { enabled: true }, auth: { selectedType: "openai" } },
  general: { enableAutoUpdate: false, enableAutoUpdateNotification: false },
  telemetry: { enabled: false },
  hooks: Object.fromEntries(["SessionStart", "UserPromptSubmit", "Stop", "Notification", "PreToolUse", "PostToolUse", "PostToolUseFailure", "PermissionDenied", "StopFailure", "SessionEnd"].map((name) => [name, [{
    hooks: [{ type: "command", name: "fixture-observer", command: `${quote(process.execPath)} ${quote(observer)}` }],
  }]])),
};
fs.writeFileSync(path.join(profile, "settings.json"), JSON.stringify(settings, null, 2));
const systemSettings = path.join(root, "system-settings.json");
const environment = {
  HOME: home, QWEN_HOME: profile, DURE_HOME: path.join(home, ".dure"),
  OPENAI_API_KEY: "fixture-only", QWEN_CODE_SYSTEM_SETTINGS_PATH: systemSettings,
  QWEN_CODE_SYSTEM_DEFAULTS_PATH: systemSettings,
  TERM: "xterm-256color", LANG: "en_US.UTF-8",
  PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin:/usr/sbin:/sbin`,
  HMUX_DISCOVERY_ROOT: process.env.HMUX_DISCOVERY_ROOT, TMPDIR: root,
};
const readEvents = () => fs.existsSync(eventsPath)
  ? fs.readFileSync(eventsPath, "utf8").trim().split("\n").filter(Boolean).map(JSON.parse) : [];
const waitFor = async (observe, label) => {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    const value = await observe();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`Missing observation: ${label}`);
};
const writeEvidence = () => fs.writeFileSync(evidencePath, JSON.stringify(evidence, null, 2), { mode: 0o600 });
let active;
let releaseModel;
const server = http.createServer(async (request, response) => {
  try {
    // The CLI probes model discovery before trust. This fixture offers
    // only chat completions, for the explicit model in the launch plan.
    if (request.method === "GET" && ["/v1/models", "/props"].includes(request.url)) {
      response.writeHead(404); response.end(); return;
    }
    let bytes = "";
    for await (const chunk of request) bytes += chunk;
    const body = JSON.parse(bytes);
    evidence.modelRequests.push({ case: active?.name, url: request.url, body });
    const owner = active;
    response.on("close", () => { if (!response.writableEnded) owner.modelAborted = true; });
    await new Promise((resolve) => { releaseModel = resolve; });
    if (response.destroyed) return;
    const responses = (body.messages ?? []).filter((message) => message.role === "tool");
    const permissionCase = !active.checkingMessages && ["default", "auto_edit", "yolo"].includes(active.name);
    let call;
    if (permissionCase && responses.length === 0) {
      call = { name: "write_file", arguments: JSON.stringify({ file_path: active.editPath, content: "fixture edit\n" }) };
    } else if (permissionCase && responses.length === 1) {
      call = { name: "run_shell_command", arguments: JSON.stringify({
        command: `touch ${quote(active.shellStartedPath)}; while [ ! -e ${quote(active.shellReleasePath)} ]; do sleep 0.05; done; printf 'fixture shell\n' > ${quote(active.shellPath)}`,
        description: "Write the disposable permission fixture",
      }) };
    }
    const delta = call ? { role: "assistant", tool_calls: [{ index: 0, id: `call-${responses.length}`, type: "function", function: call }] }
      : { role: "assistant", content: `DURE_QWEN_OK_${active.name}` };
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    for (const [chunk, finish] of [[delta, null], [{}, call ? "tool_calls" : "stop"]]) {
      response.write(`data: ${JSON.stringify({ id: `chatcmpl-${active.name}`, object: "chat.completion.chunk", created: 1,
        model: body.model, choices: [{ index: 0, delta: chunk, finish_reason: finish }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`);
    }
    response.end("data: [DONE]\n\n");
  } catch (error) {
    evidence.serverError = String(error);
    response.writeHead(500); response.end();
  }
});
const command = async (args) => {
  const { stdout } = await execute(cli, ["--json", ...args], { env: environment, cwd: workspace, timeout: 20_000 });
  return JSON.parse(stdout);
};
const cleanup = async () => {
  if (!active) return;
  active.events = readEvents().slice(active.eventOffset);
  if (fs.existsSync(path.join(workspace, "provider-output.bin"))) {
    active.terminalOutput = fs.readFileSync(path.join(workspace, "provider-output.bin"), "utf8");
  }
  writeEvidence();
  // The bridge owns and reaps its direct, unreaped child; no PID discovery or pattern kill.
  if (fs.existsSync(path.join(workspace, "provider-child.json"))) {
    fs.writeFileSync(path.join(workspace, "stop-provider"), "stop");
    await waitFor(() => fs.existsSync(path.join(workspace, "provider-exit.json")), "owned Qwen child reaped");
    active.child = JSON.parse(fs.readFileSync(path.join(workspace, "provider-child.json"), "utf8"));
    active.exit = JSON.parse(fs.readFileSync(path.join(workspace, "provider-exit.json"), "utf8"));
    assert.equal(active.exit.waitedPid, active.child.pid);
  }
  if (fs.existsSync(path.join(workspace, "provider-output.bin"))) {
    active.terminalOutput = fs.readFileSync(path.join(workspace, "provider-output.bin"), "utf8");
  }
  active.events = readEvents().slice(active.eventOffset);
  writeEvidence();
  active = undefined;
};
try {
  const artifact = await cargoArtifact(["test", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
    "-p", "dure-provider-adapter", "--test", "qwen", "--no-run"], "qwen");
  const plansPath = path.join(root, "plans.json");
  await run(artifact, ["--ignored", "--exact", "publish_qwen_conformance_launches"], {
    env: { ...process.env, DURE_QA_QWEN_PLANS: plansPath },
  });
  const plans = JSON.parse(fs.readFileSync(plansPath, "utf8"));
  const control = path.join(root, "control");
  fs.mkdirSync(control, { mode: 0o700 });
  fs.copyFileSync(path.join(repository, "crates/dure-app/resources/managed-hook-report.mjs"), path.join(control, "managed-hook-report.mjs"));
  const hookPath = path.join(control, "managed-qwen-hook.mjs");
  fs.writeFileSync(hookPath, fs.readFileSync(path.join(repository, "crates/dure-app/resources/managed-qwen-hook.mjs"), "utf8")
    .replace('"__DURE_HMUX_RUNTIME_EXECUTABLE__"', JSON.stringify(runtime)), { mode: 0o600 });
  const originalSettings = fs.readFileSync(path.join(profile, "settings.json"), "utf8");
  environment.DURE_QWEN_HOOK_PATH = prepareQwenExtension(control, environment);
  evidence.version = (await execute(qwen, ["--version"], { env: environment, cwd: workspace, timeout: 20_000 })).stdout.trim();
  const expectedVersion = process.env.DURE_QA_QWEN_VERSION ?? "0.33.1";
  assert(["0.33.1", "0.24.0"].includes(expectedVersion), "unqualified Qwen version");
  assert.equal(evidence.version, expectedVersion, "requalify explicitly when upgrading the fixture CLI");
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  environment.OPENAI_BASE_URL = `http://127.0.0.1:${server.address().port}/v1`;
  const title = "Fix login bug";
  let original;
  let decoy;
  for (const name of ["initial", "default", "auto_edit", "yolo", "decoy", "resume",
    "repeat"]) {
    for (const file of ["stop-provider", "provider-child.json", "provider-exit.json", "provider-output.bin"]) {
      fs.rmSync(path.join(workspace, file), { force: true });
    }
    const plan = plans[name] ?? plans.initial;
    assert.equal(plan.executable, "qwen");
    active = { name, eventOffset: readEvents().length,
      editPath: path.join(workspace, `${name}-edit.txt`), shellPath: path.join(workspace, `${name}-shell.txt`),
      shellStartedPath: path.join(workspace, `${name}-shell-started`),
      shellReleasePath: path.join(workspace, `${name}-shell-release`),
      arguments: plan.arguments.map((argument) => argument === "__DURE_RESUME__" ? original.conversation_id : argument),
    };
    evidence.cases.push(active);
    const request = Buffer.from(JSON.stringify({
      schema: "hmux-managed-create-v1", schemaVersion: 1,
      idempotencyKey: `native-qwen-${name}`, sessionId: `native-qwen-${name}`,
      workspaceId: "native-qwen-workspace", providerId: "qwen-code",
      permissionMode: name === "yolo" ? "bypass_approvals" : "default",
      providerCwd: workspace, initialRows: 40, initialColumns: 100,
      command: ["python3", path.join(repository, "scripts/qa/fixtures/native-provider-input-bridge.py"), qwen, ...active.arguments],
    }));
    const frame = Buffer.alloc(4 + request.length);
    frame.writeUInt32BE(request.length); request.copy(frame, 4);
    // A Host started from another Qwen's shell must give its own editor a clean launch.
    const launchEnv = name === "initial" ? { ...environment, QWEN_CODE: "1" } : environment;
    const created = await new Promise((resolve, reject) => {
      const child = execFile(runtime, ["--no-autostart", "internal-hmux-managed-create"],
        { env: launchEnv, cwd: workspace, encoding: "buffer", timeout: 20_000 },
        (error, stdout) => error ? reject(error) : resolve(JSON.parse(stdout.subarray(4).toString())));
      child.stdin.end(frame);
    });
    assert.equal(created.state, "completed", JSON.stringify(created));
    const session = (await command(["ls"])).find((entry) => entry.session_id === `native-qwen-${name}`);
    assert(session);
    const fence = Object.fromEntries(["workspace_id", "session_id", "runner_principal", "runner_instance",
      "channel_epoch", "host_instance_id", "terminal_epoch"].map((key) => [key, session[key]]));
    // Inspect both processes the fixture owns while the provider starts.
    const childFile = path.join(workspace, "provider-child.json");
    const { pid, parentPid } = await waitFor(() => fs.existsSync(childFile)
      && JSON.parse(fs.readFileSync(childFile, "utf8")), "provider child");
    await waitFor(async () => {
      const { stdout } = await execute("/bin/ps", ["-ww", "-p", `${pid},${parentPid}`, "-o", "pid=,command="]);
      assert(!stdout.includes(plan.prompt.split(" ")[0]), "the brief must stay out of the launch command");
      return stdout.trim().split("\n").some((line) => line.trim().startsWith(`${pid} `) && line.includes(qwen)
        && !line.includes("native-provider-input-bridge.py"));
    }, "provider executable");
    const events = () => readEvents().slice(active.eventOffset);
    const current = () => command(["session", "show", session.session_id]);
    const waitForWork = (label) => waitFor(async () => {
      const observed = (await current()).agentRuntimeState;
      return observed?.activity === "working" && observed.source === "provider_event"
        && observed.attention === "none" && observed;
    }, name + ": " + label);
    const advanceModel = async () => {
      await waitFor(() => releaseModel, `${name}: model request started`);
      const state = await waitForWork("model work must reach Host activity");
      (active.working ??= []).push(state);
      assert.equal(state?.activity, "working", "Qwen model work must reach Host activity");
      assert.equal(state?.source, "provider_event");
      assert.equal(state.attention, "none");
      const release = releaseModel; releaseModel = undefined; release();
    };
    const notifications = () => events().filter((event) => event.hook_event_name === "Notification" && event.notification_type === "permission_prompt");
    const screen = async () => (await command(["read", session.session_id, "--workspace", session.workspace_id, "--lines", "40"])).lines.join("\n");
    const enter = () => command(["command-input", "--target", session.session_id,
      "--expected-fence-json", JSON.stringify(fence), "--key", "Enter"]);
    const approve = async () => {
      await waitFor(async () => (await screen()).toLowerCase().includes("allow once"), `${name}: permission menu rendered`);
      const blocked = await waitFor(async () => {
        const observed = (await current()).agentRuntimeState;
        return observed?.attention === "approval_required" && observed;
      }, name + ": permission request must reach the Host");
      (active.blocked ??= []).push(blocked);
      assert.equal(blocked.activity, "waiting");
      assert.equal(blocked.attention, "approval_required");
      await enter();
    };
    const quit = async () => {
      // Hook delivery precedes the CLI render. Type, observe the draft, then
      // press Enter as a user would; this is not a busy paste/submit test.
      await command(["command-input", "--target", session.session_id,
        "--expected-fence-json", JSON.stringify(fence), "--text", "/quit"]);
      await waitFor(async () => {
        const text = await screen();
        return /[>*] \/quit/u.test(text) && !text.includes("Executing Hook");
      }, `${name}: quit draft rendered after hooks`);
      await enter();
      await waitFor(() => fs.existsSync(path.join(workspace, "provider-exit.json")), `${name}: native quit reaped`);
      assert.equal(JSON.parse(fs.readFileSync(path.join(workspace, "provider-exit.json"), "utf8")).status, 0);
      active.shutdown = (await current()).agentRuntimeState;
      assert(active.shutdown === null || active.shutdown?.activity === "waiting", "shutdown must not leave a working lease");
    };
    const trust = "Do you trust this folder?";
    if (name === "initial") await waitFor(async () => (await screen()).includes(trust), "folder trust");
    const sent = await command(["command-input", "--target", session.session_id,
      "--expected-fence-json", JSON.stringify(fence), "--text", plan.prompt,
      "--fresh-agent-prompt-ms", name === "initial" ? "2000" : "15000"]);
    if (name === "initial") {
      // Let the sender leave before the person answers. The Host alone
      // owns the pending brief from here.
      assert.equal(sent.receipt.state, "held");
      assert((await screen()).includes(trust));
      assert(!events().some((event) => event.hook_event_name === "UserPromptSubmit"));
      assert.equal(evidence.modelRequests.length, 0);
      await enter();
    } else {
      assert.equal(sent.receipt.state, "written_to_pty");
    }
    const restarted = name === "initial" && evidence.version === "0.33.1";
    const starts = () => events().filter((event) => event.hook_event_name === "SessionStart");
    const started = await waitFor(() => starts()[restarted ? 1 : 0], name + ": session start");
    if (restarted) {
      const first = starts()[0];
      const end = events().find((event) => event.hook_event_name === "SessionEnd");
      assert.equal(end?.session_id, first.session_id);
      assert.equal(end.reason, "prompt_input_exit");
      assert.equal(started.source, "startup");
      assert.notEqual(started.session_id, first.session_id);
    }
    active.sessionId = started.session_id;
    await advanceModel();
    const submitted = await waitFor(() => events().find((event) => event.hook_event_name === "UserPromptSubmit"), name + ": submitted");
    assert.equal(submitted.session_id, started.session_id);
    if (name === "default") {
      await waitFor(() => notifications().length === 1, "default: edit approval requested");
      assert(!fs.existsSync(active.editPath), "default must wait for edit approval");
      await approve();
    }
    if (["default", "auto_edit", "yolo"].includes(name)) {
      await waitFor(() => fs.existsSync(active.editPath), `${name}: edit executed`);
      await advanceModel();
      if (name !== "yolo") {
        await waitFor(() => notifications().length === (name === "default" ? 2 : 1), `${name}: shell approval requested`);
        assert(!fs.existsSync(active.shellPath), `${name} must wait for shell approval`);
        await approve();
      }
      await waitFor(() => fs.existsSync(active.shellStartedPath), `${name}: shell started`);
      // Observe the held tool after the provider has accepted permission.
      active.executingShell = await waitForWork("approved shell work must reach Host activity");
      fs.writeFileSync(active.shellReleasePath, "release");
      await waitFor(() => fs.existsSync(active.shellPath), `${name}: shell executed`);
      assert.equal(fs.readFileSync(active.editPath, "utf8"), "fixture edit\n");
      assert.equal(fs.readFileSync(active.shellPath, "utf8"), "fixture shell\n");
      await advanceModel();
    }
    const ended = await waitFor(() => events().find((event) => event.hook_event_name === "Stop"), `${name}: response completed`);
    assert.equal(ended.session_id, started.session_id);
    assert.equal(ended.last_assistant_message, `DURE_QWEN_OK_${name}`);
    await waitFor(async () => (await current()).agentRuntimeState?.turn_completed_count === "1", `${name}: Host completion`);
    const settled = await current();
    active.settled = settled.agentRuntimeState;
    assert.equal(active.settled.activity, "waiting");
    assert.equal(active.settled.attention, "none");
    assert.equal(settled.providerConversationIdentity?.conversation_id, started.session_id);
    assert.equal(fs.readFileSync(path.join(profile, "settings.json"), "utf8"), originalSettings, "user hooks must remain unchanged");
    const mainFence = { ...environment, ...Object.fromEntries(Object.entries(fence)
      .map(([key, value]) => [`HMUX_${key.toUpperCase()}`, value])) };
    const invokeHook = (input, env = mainFence) => new Promise((resolve, reject) => {
      const child = execFile(process.execPath, [hookPath], { env, timeout: 5000 },
        (error, output) => error ? reject(error) : resolve(assert.equal(output, "{}")));
      child.stdin.end(JSON.stringify(input));
    });
    if (restarted) {
      await invokeHook(starts()[0]);
      await invokeHook({ ...submitted, session_id: starts()[0].session_id });
      const after = await current();
      assert.deepEqual(after.agentRuntimeState, active.settled, "late reports cannot reopen the first turn");
      assert.deepEqual(after.providerConversationIdentity, settled.providerConversationIdentity);
    }
    await invokeHook(ended);
    assert.equal((await current()).agentRuntimeState.turn_completed_count, "1", "replayed completion must be idempotent");
    const subagentTranscript = path.join(workspace, `${name}-subagent.jsonl`);
    fs.writeFileSync(subagentTranscript, JSON.stringify({ sessionId: ended.session_id, kind: "subagent" }) + "\n");
    await invokeHook({ ...ended, hook_event_name: "UserPromptSubmit", transcript_path: subagentTranscript, agent_id: "fixture-subagent" });
    assert.deepEqual((await current()).agentRuntimeState, active.settled, "subagent hooks cannot replace main activity");
    for (const missing of [false, true]) {
      const reportEnvironment = { ...mainFence };
      if (missing) delete reportEnvironment.HMUX_TERMINAL_EPOCH;
      else reportEnvironment.HMUX_TERMINAL_EPOCH += "-stale";
      await invokeHook({ ...ended, hook_event_name: "UserPromptSubmit" }, reportEnvironment);
      assert.deepEqual((await current()).agentRuntimeState, active.settled, "incomplete or stale hooks cannot mutate the Host");
    }
    active.approvals = notifications().length;
    assert.equal(active.approvals, name === "default" ? 2 : name === "auto_edit" ? 1 : 0);
    const prompts = events().filter((event) => event.hook_event_name === "UserPromptSubmit").map((event) => event.prompt);
    assert.deepEqual(prompts.filter((prompt) => prompt === plan.prompt), [plan.prompt], "initial prompt must be submitted once, preserving its bytes");
    const requests = evidence.modelRequests.filter((entry) => entry.case === name);
    assert.equal(requests.length, ["default", "auto_edit", "yolo"].includes(name) ? 3 : 1);
    assert(requests.every((entry) => entry.body.model === plan.model), "the CLI must use the explicitly selected model");
    active.transcriptPath = ended.transcript_path;
    assert(path.resolve(ended.transcript_path).startsWith(`${profile}${path.sep}`), "history must stay inside the private profile");
    active.transcript = fs.readFileSync(ended.transcript_path, "utf8");
    const header = JSON.parse(active.transcript.split("\n")[0]);
    assert.equal(header.sessionId, started.session_id);
    active.startedAt = header.timestamp;
    if (name === "initial") {
      original = settled.providerConversationIdentity;
      await command(["command-input", "--target", session.session_id,
        "--expected-fence-json", JSON.stringify(fence), "--text", `/rename ${title}`]);
      await waitFor(async () => (await screen()).includes(`> /rename ${title}`), "rename draft rendered");
      await enter();
      await waitFor(async () => (await screen()).includes(`─ ${title} ──`), "named editor rendered");
    }
    if (name === "decoy") decoy = ended;
    if (name === "resume") {
      assert.notEqual(original.conversation_id, decoy.session_id);
      assert.equal(started.session_id, original.conversation_id, "resume must select the exact original, not the newer decoy");
      assert.equal(started.source, "resume");
      assert(Date.parse(evidence.cases.find((entry) => entry.name === "decoy").startedAt)
        > Date.parse(evidence.cases[0].startedAt), "the decoy must actually be newer");
      const history = JSON.stringify(requests[0].body.messages);
      assert(history.includes("DURE_QWEN_INITIAL"), "resumed model request needs original history");
      assert(!history.includes("DURE_QWEN_DECOY"), "newer decoy history must not leak into exact resume");
      assert(active.transcript.includes("DURE_QWEN_RESUME"));
    }
    if (name === "repeat") {
      await command(["command-input", "--target", session.session_id,
        "--expected-fence-json", JSON.stringify(fence), "--text", "DURE_REPEAT_SECOND_TURN"]);
      await waitFor(async () => {
        const text = await screen();
        return /[>*] DURE_REPEAT_SECOND_TURN/u.test(text) && !text.includes("Executing Hook");
      }, "second turn draft rendered after hooks");
      await enter();
      await advanceModel();
      await waitFor(async () => (await current()).agentRuntimeState?.turn_completed_count === "2", "second distinct completion");
      active.repeated = (await current()).agentRuntimeState;
      assert.equal(active.repeated.activity, "waiting");
      assert.equal(active.repeated.attention, "none");
    }
    if (["auto_edit", "yolo", "resume", "repeat"].includes(name)) {
      if (name === "resume") {
        await waitFor(async () => (await screen()).includes(`─ ${title} ──`), "resumed editor retains its name");
      }
      active.checkingMessages = true;
      await checkSubmittedMessages({
        command, session, fence, waitFor, advanceModel, modelRequests: evidence.modelRequests,
        duringWork: "DURE_DURING_WORK_".padEnd(3000, "x"),
        largeOnly: name === "repeat" ? undefined : `DURE_LARGE_${name}_`,
        prompt: ({ body }) => {
          const content = body.messages.findLast((message) => message.role === "user").content;
          const text = Array.isArray(content) ? content.map((part) => part.text).join("") : content;
          // 0.33.1 encloses the expanded paste and appends its clipboard instructions.
          return /^<clipboard-paste>\n([\s\S]*)\n<\/clipboard-paste>\nEach block delimited by (?:(?!DURE_)[\s\S])*$/u.exec(text)?.[1] ?? text;
        },
      });
    }
    await quit();
    active.passed = true;
    await cleanup();
    console.log(`Qwen conformance: ${name} passed`);
  }
  assert(!evidence.serverError, evidence.serverError);
  evidence.qualification = {
    approvalExecution: evidence.cases.filter((entry) => entry.executingShell)
      .every((entry) => entry.executingShell.activity === "working" && entry.executingShell.attention === "none"),
    lifecycle: evidence.cases.every((entry) => entry.passed),
  };
  assert(Object.values(evidence.qualification).every(Boolean), "Qwen native smoke remains incomplete; see #951");
  evidence.passed = true;
} catch (error) {
  evidence.error = String(error);
  throw error;
} finally {
  releaseModel?.();
  if (active?.shellReleasePath) fs.writeFileSync(active.shellReleasePath, "release");
  try { await cleanup(); } catch (error) {
    evidence.cleanupError = String(error);
    if (!evidence.error) throw error;
  } finally {
    writeEvidence();
    server.closeAllConnections();
    if (server.listening) await new Promise((resolve) => server.close(resolve));
    console.log(JSON.stringify({ passed: evidence.passed ?? false, evidencePath }));
  }
}
