// Native QA for #1277 (sh scripts/qa/claude-hook-broker-app-smoke.sh), with the
// app open and a real Claude Code. A person starts Claude in a managed shell;
// an empty shell's upgrade restarts it, the Claude shell's upgrade is refused,
// and the shell-to-agent conversion promotes it to a managed agent with its
// exact conversation. That agent has the hook the app published: its turns and
// approvals reach the Host through the broker. Where the runner names the app's
// process (DURE_QA_APP_PID, Linux), the app then quits during one of the
// agent's turns and the Host keeps learning of them. A stand-in answers the
// Messages API on DURE_QA_HOOK_API_PORT.
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";
import { replyClaudeMessage } from "./lib/claude-messages-reply.mjs";

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const cli = required("DURE_QA_HMUX_CLI");
const runtime = required("DURE_HMUX_RUNTIME_BIN");
const claude = required("HEBBIAN_QA_CLAUDE_BIN");
const discoveryRoot = required("HMUX_DISCOVERY_ROOT");
const serverPath = required("DURE_QA_SERVER_DESCRIPTOR");
const port = Number(required("DURE_QA_HOOK_API_PORT"));
const project = path.join(required("HOME"), "project");
const settingsPath = path.join(path.dirname(serverPath), "managed-claude-settings.json");
const steps = [];
const note = (step, detail = {}) => {
  steps.push({ step, ...detail });
  process.stdout.write(`${JSON.stringify({ step, ...detail })}\n`);
};

// The stand-in: a prompt about the QA check asks for Bash; any other prompt
// reads the notes; a tool result ends the turn, ten seconds later in a turn
// that asked for it slowly. Side requests answer at once.
let replies = 0;
let slowTurn = false;
const textOf = (content) => typeof content === "string" ? content
  : (content ?? []).filter((block) => block.type === "text").map((block) => block.text).join("\n");
const api = createServer((request, response) => {
  let body = "";
  request.on("data", (chunk) => { body += chunk; });
  request.on("end", () => {
    if (!request.url.startsWith("/v1/messages")) { response.writeHead(404).end(); return; }
    const parsed = JSON.parse(body || "{}");
    replies += 1;
    const id = `msg_qa_${replies}`;
    const main = (parsed.tools ?? []).some((tool) => tool.name === "Bash");
    const last = parsed.messages?.at(-1);
    if (!main) return replyClaudeMessage(response, parsed.model, [{ type: "text", text: "Hook check" }], "end_turn", id);
    if (Array.isArray(last?.content) && last.content.some((block) => block.type === "tool_result")) {
      const end = () => replyClaudeMessage(response, parsed.model, [{ type: "text", text: "Done." }], "end_turn", id);
      return slowTurn ? setTimeout(end, 10_000) : end();
    }
    slowTurn = textOf(last?.content).includes("slowly");
    if (textOf(last?.content).includes("Run the QA check")) {
      return replyClaudeMessage(response, parsed.model, [{ type: "tool_use", id: `toolu_qa_${replies}`, name: "Bash",
        input: { command: "echo hook-broker-qa > answered.txt", description: "Write the QA marker" } }], "tool_use", id);
    }
    return replyClaudeMessage(response, parsed.model, [{ type: "tool_use", id: `toolu_qa_${replies}`, name: "Read",
      input: { file_path: path.join(project, "notes.txt") } }], "tool_use", id);
  });
});
await new Promise((resolve) => api.listen(port, "127.0.0.1", resolve));

function runHmux(args, options = {}) {
  const result = spawnSync(cli, ["--discovery-root", discoveryRoot, ...args],
    { cwd: project, encoding: "utf8", timeout: options.timeout ?? 30_000, env: process.env });
  if (result.status !== 0) throw new Error(`hmux ${args.join(" ")} failed (${result.status}): ${result.stderr || result.stdout}`);
  return result.stdout;
}
const json = (args) => JSON.parse(runHmux(["--json", ...args]));
async function waitFor(description, predicate, timeoutMs = 90_000) {
  const deadline = Date.now() + timeoutMs;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const value = await predicate();
      if (value) return value;
    } catch (error) { lastError = error; }
    await sleep(250);
  }
  throw new Error(`timed out waiting for ${description}${lastError ? `: ${String(lastError)}` : ""}`);
}
async function post(route, payload) {
  const server = JSON.parse(readFileSync(serverPath, "utf8"));
  const response = await fetch(`http://127.0.0.1:${server.port}${route}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${server.token}`, "Content-Type": "application/json" },
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(120_000),
  });
  const body = await response.json().catch(() => null);
  if (!response.ok || !body?.ok) throw Object.assign(new Error(`${route} failed (${response.status}): ${JSON.stringify(body)}`), { body });
  return body;
}
// The app's window closes as a person closes it; its process is this run's
// child, so a process that ended stays listed as a zombie.
async function quitApp(pid) {
  const closed = spawnSync("wmctrl", ["-c", "Dure"], { encoding: "utf8" });
  if (closed.status !== 0) throw new Error(`could not close the app's window: ${closed.stderr}`);
  await waitFor("the app to quit", () => {
    try { return /\) Z /.test(readFileSync(`/proc/${pid}/stat`, "utf8")); } catch { return true; }
  });
}
const screenshot = (name) => {
  if (process.env.DURE_QA_APP_PID && process.env.DURE_QA_EVIDENCE_DIR) {
    spawnSync("import", ["-window", "root", path.join(process.env.DURE_QA_EVIDENCE_DIR, `${name}.png`)]);
  }
};
const quote = (value) => `'${value.replaceAll("'", `'"'"'`)}'`;
// The exact generation a write must reach, as the Host names it now.
const fenceJson = (pane) => {
  const { workspace_id, session_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch } =
    json(["session", "show", pane.sessionId]);
  return JSON.stringify({ workspace_id, session_id, runner_principal, runner_instance,
    channel_epoch: String(channel_epoch), host_instance_id, terminal_epoch });
};

let referenceName;
let agentPane;
try {
  // The app published the hook with its runtime (#1277).
  await waitFor("published managed Claude settings", () => existsSync(settingsPath));
  const settings = JSON.parse(readFileSync(settingsPath, "utf8"));
  const shim = readFileSync(settings.hooks.Stop[0].hooks[0].command, "utf8");
  if (!/^export DURE_HMUX_RUNTIME_EXECUTABLE='[^']+'$/m.test(shim)) throw new Error(`hook names no runtime: ${shim}`);
  note("published-hook", { exportsRuntime: true });

  referenceName = `hook-broker-ref-${process.pid}`;
  const reference = json(["new", "--name", referenceName, "--runtime", runtime, "--", "/bin/sh"]);
  await waitFor("reference shell", () => json(["session", "show", reference.sessionId]).lifecycle === "ready");
  // A first app load can spend minutes before the window claims requests;
  // an unclaimed request changed nothing, so it is safe to send again.
  const attached = await waitFor("the window to claim the first pane request", async () => {
    try {
      return await post("/hmux/attach", { name: referenceName, cwd: project });
    } catch (error) {
      if (error.body?.error?.deliveryState === "unclaimed") return false;
      throw error;
    }
  }, 300_000);
  // A conversion promotes the shell into the project that owns its folder.
  await post("/project/add", { path: project, hostId: "local" });
  const claudeShell = (await post("/pane/create", { referenceSessionId: reference.sessionId,
    referencePanelId: attached.pane.panelId, direction: "right", cwd: project })).pane;
  const emptyShell = (await post("/pane/create", { referenceSessionId: claudeShell.sessionId,
    referencePanelId: claudeShell.panelId, direction: "below", cwd: project })).pane;
  agentPane = { sessionId: claudeShell.sessionId, panelId: claudeShell.panelId, workspaceId: claudeShell.binding.workspaceId };
  if (claudeShell.runtime !== "hmux_managed_v1" || emptyShell.runtime !== "hmux_managed_v1") {
    throw new Error(`unexpected shell panes: ${JSON.stringify({ claudeShell, emptyShell })}`);
  }
  const snapshot = () => json(["session", "snapshot", agentPane.sessionId, "--workspace", agentPane.workspaceId]);
  const state = () => snapshot().agentRuntimeState ?? {};
  const turns = () => Number(state().turn_completed_count ?? 0);
  const identity = () => {
    const found = json(["session", "show", agentPane.sessionId, "--workspace", agentPane.workspaceId]).providerConversationIdentity;
    return found?.conversationId ?? found?.conversation_id ?? null;
  };
  const keys = (...args) => runHmux(["--json", "send-keys", "--target", agentPane.sessionId, "--workspace",
    agentPane.workspaceId, "--expected-fence-json", fenceJson(agentPane), ...args]);
  const prompt = async (text) => {
    await sleep(1500);
    keys("-l", text);
    await sleep(500);
    keys("Enter");
  };
  const turnEnded = (count) => waitFor(`the Host to count turn ${count}`, () => {
    const now = state();
    return Number(now.turn_completed_count) === count && now.activity === "waiting" && now.attention === "none" && now;
  });
  // Claude asks to run a command; the Host projects the approval, and the
  // person's answer runs it.
  const answerApproval = async () => {
    const marker = path.join(project, "answered.txt");
    rmSync(marker, { force: true });
    await prompt("Run the QA check");
    const pending = await waitFor("the Host to project the approval", () => {
      const now = state();
      return now.attention === "approval_required" && now.attention_id && now;
    });
    await sleep(2500);
    screenshot(`approval-${steps.length}`);
    keys("Enter");
    await waitFor("the approved command to run", () => existsSync(marker));
    return { request: pending.approval_request, source: pending.source };
  };

  // A person starts Claude in the shell and finishes one turn.
  runHmux(["--json", "command-input", "--target", claudeShell.sessionId, "--workspace", claudeShell.binding.workspaceId,
    "--expected-fence-json", fenceJson(claudeShell), "--text", quote(claude), "--submit"]);
  await sleep(6000);
  await prompt("Read the notes");
  const conversation = await waitFor("Claude's transcript of the first turn", () => {
    const root = path.join(required("HOME"), ".claude", "projects");
    const transcript = readdirSync(root, { recursive: true }).find((name) => name.endsWith(".jsonl"));
    return transcript && readFileSync(path.join(root, transcript), "utf8").includes('"Done."') && path.basename(transcript, ".jsonl");
  });
  const shell = await waitFor("the Host to name the shell's agent", () => {
    const now = snapshot();
    return now.agentIdentity?.agent === "claude" && now;
  });
  note("claude-in-shell", { conversation, agent: shell.agentIdentity.agent, source: shell.agentIdentity.source });
  await sleep(2000);
  screenshot("claude-in-shell");

  // Managed shell upgrade: the empty shell restarts; the Claude shell refuses.
  const upgraded = await post("/hmux/upgrade", { targetPanelId: emptyShell.panelId, confirmRestart: true, forceRestart: true });
  note("empty-shell-upgrade", { outcome: upgraded.upgrade?.outcome, action: upgraded.upgrade?.action,
    newSession: upgraded.pane?.sessionId !== emptyShell.sessionId });
  if (!upgraded.pane?.sessionId || upgraded.pane.sessionId === emptyShell.sessionId) {
    throw new Error(`the empty shell was not restarted: ${JSON.stringify(upgraded)}`);
  }
  let refused;
  try {
    await post("/hmux/upgrade", { targetPanelId: claudeShell.panelId, confirmRestart: true, forceRestart: true });
  } catch (error) { refused = error.body ?? { message: error.message }; }
  note("claude-shell-upgrade", { refused: Boolean(refused), error: refused?.error ?? refused });
  if (!refused || !JSON.stringify(refused).includes("conversation-preserving rehost")) {
    throw new Error(`the Claude shell's upgrade was not refused as an agent: ${JSON.stringify(refused)}`);
  }

  // Shell-to-agent conversion keeps the exact conversation and pane.
  const preview = await waitFor("conversion preview", async () => {
    const response = await post("/hmux/convert", { name: claudeShell.sessionId, targetPanelId: claudeShell.panelId, to: "managed" });
    return response?.preview === true ? response : false;
  });
  const converted = await post("/hmux/convert", { name: claudeShell.sessionId, targetPanelId: claudeShell.panelId,
    to: "managed", confirmRestart: true });
  agentPane = { sessionId: converted.pane.sessionId, panelId: converted.pane.panelId,
    workspaceId: json(["session", "show", converted.pane.sessionId]).workspace_id };
  note("converted", { previewConversation: preview.conversion?.conversationId, outcome: converted.conversion?.outcome,
    conversation: converted.conversion?.conversationId, samePane: converted.pane?.panelId === claudeShell.panelId,
    newSession: converted.pane?.sessionId !== claudeShell.sessionId });
  if (converted.conversion?.outcome !== "converted" || converted.conversion?.conversationId !== conversation
    || converted.pane?.panelId !== claudeShell.panelId) {
    throw new Error(`unexpected conversion: ${JSON.stringify(converted)}`);
  }

  // With the app open, the managed agent's hook reports through the broker.
  await waitFor("the converted session", () => json(["session", "show", agentPane.sessionId]).lifecycle === "ready");
  await sleep(6000);
  let count = turns();
  await prompt("Read the notes again");
  const first = await turnEnded(count += 1);
  note("turn-ended", { turnsCompleted: first.turn_completed_count, source: first.source, sameConversation: identity() === conversation });
  if (identity() !== conversation) throw new Error(`the Host runs another conversation: ${identity()}`);
  note("approval-projected", await answerApproval());
  // The approved turn may count or not (#1279); the next one ends the approval.
  await waitFor("the approved turn to end", () => snapshot().agentRuntimeState?.program_status?.state === "done");
  await sleep(2000);
  count = turns();
  await prompt("Read the notes once more");
  note("next-turn-ended", { turnsCompleted: (await turnEnded(count += 1)).turn_completed_count });

  // The app quits during a turn; that turn's end, a new approval and a later
  // turn still reach the Host, in the same conversation.
  const appPid = process.env.DURE_QA_APP_PID;
  if (appPid) {
    const appPort = JSON.parse(readFileSync(serverPath, "utf8")).port;
    const appAnswers = () => fetch(`http://127.0.0.1:${appPort}/ping`).then(() => true, () => false);
    if (!await appAnswers()) throw new Error("the app does not answer before it quits");
    await prompt("Read the notes slowly");
    await waitFor("the turn the app quits in", () => state().activity === "working");
    screenshot("working-before-quit");
    await quitApp(appPid);
    const during = state();
    note("app-quit-mid-turn", { activity: during.activity, turnsCompleted: during.turn_completed_count, appAnswers: await appAnswers() });
    if (during.activity !== "working" || Number(during.turn_completed_count) !== count || await appAnswers()) {
      throw new Error(`the app did not quit during the turn: ${JSON.stringify(during)}`);
    }
    note("turn-ended-without-app", { turnsCompleted: (await turnEnded(count += 1)).turn_completed_count });
    note("approval-projected-without-app", await answerApproval());
    await waitFor("the approved turn to end", () => snapshot().agentRuntimeState?.program_status?.state === "done");
    await sleep(2000);
    count = turns();
    await prompt("Read the notes a last time");
    const last = await turnEnded(count += 1);
    note("next-turn-without-app", { turnsCompleted: last.turn_completed_count, source: last.source, sameConversation: identity() === conversation });
    if (identity() !== conversation) throw new Error(`the Host runs another conversation: ${identity()}`);
  }
  process.stdout.write(`${JSON.stringify({ ok: true, steps: steps.length })}\n`);
} catch (error) {
  if (agentPane && process.env.DURE_QA_EVIDENCE_DIR) {
    try {
      writeFileSync(path.join(process.env.DURE_QA_EVIDENCE_DIR, "failure-terminal.json"),
        runHmux(["--json", "session", "snapshot", agentPane.sessionId, "--workspace", agentPane.workspaceId]));
    } catch {}
  }
  throw error;
} finally {
  if (agentPane) {
    await post("/hmux/stop", { name: agentPane.sessionId, targetPanelId: agentPane.panelId, confirm: true }).catch(() => {});
  }
  if (referenceName) {
    try { runHmux(["kill", referenceName], { timeout: 10_000 }); } catch {}
  }
  api.close();
}
