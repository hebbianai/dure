import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand } from "../cli/lib/runs-command.mjs";
import { receipt as applyingReceipt, succeededNativeReceipt, succeededStructuredReceipt, trustGatedNativeReceipt }
  from "./fixtures/agent-spawn-receipts.mjs";

/** `launched` as it was while its launch stage had failed with `error`. */
function stoppedAtLaunch(launched, error) {
  const [worktree, { stage, inputs }] = launched.completed;
  return { ...launched, state: "retry_required", completed: [worktree],
    recovery: { kind: "retry_required", stage, failed_attempt: 1, inputs, ...error } };
}
const loginRefused = () => stoppedAtLaunch(succeededStructuredReceipt(),
  { error_code: "codex_app_server_credential_unavailable" });

/** `dure runs show` for the Run `receipt` records. Its Agent has no runtime
 * unless `runtime` gives one; `status` answers the receipt read instead. */
function shown(receipt, { runtime, status } = {}) {
  const { plan } = receipt;
  const entry = { operationId: receipt.operationId, agentId: plan.agentId, name: plan.request.agentName,
    providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
    launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
  const requestBackend = vi.fn(async (_profile, request) => {
    switch (request.operation) {
      case "agent_spawn.list": return { result: { schemaVersion: 1, runs: [entry], nextCursor: null } };
      case "agent_spawn.status": return status ? status() : { result: { schemaVersion: 1, receipt } };
      case "agent_runtime.projection.inspect":
        return { result: runtime ?? { schemaVersion: 1, state: "unmanaged", agentId: plan.agentId } };
      default: throw new Error(`Unexpected operation ${request.operation}`);
    }
  });
  const backend = { profile: { id: "local", transport: { kind: "local" } } };
  const collect = (action = "show", opts = {}, expected) => collectRunsCommand({ opts: { rest: [action, entry.name], ...opts },
    resolveBackend: async () => (expected ? { profile: { ...backend.profile, expected } } : backend), resolveTarget: async () => ({ state: "selected", spaceId: "desk" }),
    requestBackend, run: vi.fn() });
  const operations = () => requestBackend.mock.calls.map(([, request]) => request.operation);
  return { entry, collect, operations, requestBackend };
}

/** The runtime a terminal Run's receipt says its launch made. */
function launchedRuntime({ plan, completed }) {
  const { session } = completed.find(({ stage }) => stage === "runtime_launch").evidence;
  const { projectId } = plan.authority;
  return { schemaVersion: 1, state: "stable", receipt: { schemaVersion: 1, agentId: plan.agentId, selectionRevision: 1,
    providerId: plan.request.providerId, executionProfile: plan.request.executionProfile,
    permissionMode: plan.request.permissionMode, authority: { interactionProfile: "native_cli", authority: { ...session,
      runtimeWorkspaceId: plan.workspaceId,
      binding: { agentId: plan.agentId, sessionId: session.sessionId, runtimeKindId: "runtime.hmux" } } } },
  projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
    agent: { agentId: plan.agentId, providerId: plan.request.providerId, workspaceId: plan.workspaceId },
    workspace: { workspaceId: plan.workspaceId, projectId, rootPath: "/repo" }, project: { projectId, rootPath: "/repo" } } };
}

const NO_RUNTIME = "codex-1: no runtime recorded on its backend, which open, switch-account and resume need";
const commands = (text) => text.split("\n").filter((line) => /^(Open|Switch account|Recover): /u.test(line));

describe("dure runs show says how far a launch got", () => {
  it("names the stage and the error of a launch that stopped, and offers no command its Agent can't take", async () => {
    const f = shown(loginRefused());
    const report = await f.collect();
    expect(report).toMatchObject({ ok: true, runtime: { state: "unmanaged" } });
    // Schedules and workflows start Runs too, so dure run's own advice stays out.
    expect(report.launch).toEqual({ state: "retry_required", stage: "structured_launch",
      error: { code: "codex_app_server_credential_unavailable", detail: null, message: null } });
    const text = formatRunsCommand(report);
    expect(text.split("\n")).toEqual([
      NO_RUNTIME,
      "Launch: retry_required at structured_launch",
      "Error: codex_app_server_credential_unavailable",
      // The Agent by its short ID (#2924); the operation whole, as --operation-id takes it.
      `Operation: ${f.entry.operationId}`,
      "ID: 01234567",
    ]);
    expect(f.entry).toMatchObject({ operationId: "spawn-0123456789abcdef0123456789abcdef",
      agentId: "agent-0123456789abcdef0123456789abcdef" });
    expect(commands(text)).toEqual([]);
  });

  it("says that a launch waiting for the person's answer about its folder goes on by itself (#3896)", async () => {
    const detail = "waiting for the person to answer in Dure whether to trust /work/cedar";
    const waiting = stoppedAtLaunch(succeededNativeReceipt(),
      { error_code: "agent_spawn_waiting_for_folder_trust", error_detail: detail });
    const report = await shown(waiting).collect();
    const { message } = report.launch.error;
    expect(message).toMatch(/^The agent has not started: Dure is asking the person whether to trust its folder, /u);
    // A phone hears of a server's folder from that app (#4448).
    expect(message).toMatch(/for a server in the app on the computer that added it, once that app is connected, /u);
    expect(message).toMatch(/only they can answer\. They answer in .* or on the phone paired with that computer\. Once they trust it, the agent starts by itself\./u);
    // Its account may have gone by the time someone looks: the app then offers only to end it.
    expect(message).toMatch(/they can only end this start there\.$/u);
    // A schedule or a workflow may have started it, and this is runs show already.
    expect(message).not.toMatch(/command|runs show/u);
    expect(formatRunsCommand(report)).toContain("Launch: retry_required at runtime_launch\n" +
      `Error: agent_spawn_waiting_for_folder_trust\nDetail: ${detail}\n${message}\n`);
  });

  it("says that the person chose not to trust the folder of a launch that ended", async () => {
    const declined = stoppedAtLaunch(succeededNativeReceipt(), {});
    Object.assign(declined, { state: "failed", recovery: { kind: "none" }, terminalCode: "agent_spawn_folder_not_trusted" });
    expect(formatRunsCommand(await shown(declined).collect())).toContain(
      "Error: agent_spawn_folder_not_trusted\nThe agent did not start, because the person chose not to trust ");
  });

  it("does not say that nothing runs when the backend could not record the provider's session", async () => {
    const detail = "provider session session-1 is running but its Agent was not recorded (store busy)";
    const unbound = stoppedAtLaunch(succeededNativeReceipt(),
      { error_code: "agent_spawn_native_binding_failed", error_detail: detail });
    const text = formatRunsCommand(await shown(unbound).collect());
    expect(text).toContain(`${NO_RUNTIME}\nLaunch: retry_required at runtime_launch\n` +
      `Error: agent_spawn_native_binding_failed\nDetail: ${detail}\n`);
  });

  it("reads the receipt before the runtime, so a launch that finishes meanwhile is not called stopped", async () => {
    const launched = succeededNativeReceipt();
    const f = shown({ ...launched, state: "inspect_before_retry" }, { runtime: launchedRuntime(launched),
      status: () => ({ result: { schemaVersion: 1, receipt: launched } }) });
    const report = await f.collect();
    expect(f.operations()).toEqual(["agent_spawn.list", "agent_spawn.status", "agent_runtime.projection.inspect"]);
    expect(report).not.toHaveProperty("launch");
    expect(formatRunsCommand(report).split("\n")[0]).toBe("codex-1: stable runtime selection");
  });

  it.each([["show", {}], ["open", { space: "desk" }]])(
    "gives the receipt read of %s as long as the runtime read, for a slow SSH backend", async (action, opts) => {
      const gated = trustGatedNativeReceipt();
      const f = shown(gated, { runtime: launchedRuntime(gated) });
      await f.collect(action, opts);
      const limits = Object.fromEntries(f.requestBackend.mock.calls.map(([, { operation }, { deadlineMs } = {}]) => [operation, deadlineMs]));
      expect(limits["agent_spawn.status"]).toBe(limits["agent_runtime.projection.inspect"]);
    });

  it.each([
    ["open", { space: "desk" }, "client_run_receipt_invalid"],
    ["switch-account", { account: "default" }, "account_switch_source_unavailable"],
    ["resume", {}, "rehost_native_source_unavailable"],
  ])("the backend has nothing for %s to act on for such an Agent", async (action, opts, code) => {
    expect(await shown(loginRefused()).collect(action, opts)).toMatchObject({ ok: false, error: { code } });
  });

  it("prints the bounded detail, and the stage of a launch that recorded no error", async () => {
    const conflicted = applyingReceipt();
    conflicted.state = "retry_required";
    conflicted.recovery = { kind: "retry_required", stage: "worktree", failed_attempt: 1,
      error_code: "workspace_identity_conflict", error_detail: "branch agent/codex-1 already exists",
      inputs: succeededNativeReceipt().completed[0].inputs };
    expect(formatRunsCommand(await shown(conflicted).collect())).toContain(
      "Launch: retry_required at worktree\nError: workspace_identity_conflict\nDetail: branch agent/codex-1 already exists\n");

    const lost = applyingReceipt();
    lost.state = "inspect_before_retry";
    lost.recovery = { kind: "inspect_before_retry", attempt: 1, inputs: conflicted.recovery.inputs };
    const report = await shown(lost).collect();
    expect(report.launch).toEqual({ state: "inspect_before_retry", stage: "worktree", error: null });
    expect(formatRunsCommand(report)).toContain("Launch: inspect_before_retry at worktree\nOperation: spawn-");
  });

  it("names the first uncompleted stage of a launch that failed for good", async () => {
    const failed = loginRefused();
    Object.assign(failed, { state: "failed", recovery: { kind: "none" }, terminalCode: "agent_spawn_cancelled" });
    expect(formatRunsCommand(await shown(failed).collect()))
      .toContain("Launch: failed at structured_launch\nError: agent_spawn_cancelled\n");
  });

  it("keeps the commands of an Agent whose launch stopped after it got a runtime", async () => {
    const gated = trustGatedNativeReceipt();
    const report = await shown(gated, { runtime: launchedRuntime(gated) }).collect();
    expect(report.launch).toMatchObject({ state: "prompt_delivery_uncertain", stage: "prompt_delivery" });
    const text = formatRunsCommand(report);
    expect(text.split("\n")[0]).toBe("codex-1: stable runtime selection");
    expect(text).toContain("Launch: prompt_delivery_uncertain at prompt_delivery\n" +
      "Error: agent_spawn_prompt_behind_workspace_trust\n");
    expect(commands(text)).toHaveLength(3);
  });

  describe("says what became of the prompt its Host held (#4363)", () => {
    const CAPABILITY = "agent_spawn.first_prompt.v1";
    const RECEIPT = "Launch: prompt_delivery_uncertain at prompt_delivery\nError: agent_spawn_prompt_behind_workspace_trust\n";
    /** `dure runs show` where the backend answers `firstPrompt`, if it can. */
    async function read(firstPrompt, { capabilities = [CAPABILITY], opts } = {}) {
      const gated = trustGatedNativeReceipt();
      const f = shown(gated, { runtime: launchedRuntime(gated), status: () => ({ result: { schemaVersion: 1, receipt: gated,
        ...(firstPrompt === undefined ? {} : { firstPrompt }) } }) });
      const report = await f.collect("show", { ...opts }, { capabilities });
      const [, request] = f.requestBackend.mock.calls.find(([, { operation }]) => operation === "agent_spawn.status");
      return { report, request, text: formatRunsCommand(report) };
    }
    const SEND = "Send it again: dure send codex-1 --file PROMPT_FILE (a file with the prompt's text, of which Dure keeps no copy)";

    it.each([
      ["person_prompt", ["codex-1 didn't get its first prompt: something was typed in its terminal before it could be sent. " +
        "Send it again if you still want it.", SEND]],
      ["agent_exited", ["codex-1 didn't get its first prompt: it ended before it could take it. Resume it, then send it again.",
        "Resume it: dure runs resume codex-1", SEND]],
      ["write_failed", ["codex-1 didn't get its first prompt: Dure couldn't type it into its terminal. Send it again.", SEND]],
    ])("names why the agent never got it, and the command that sends it again: %s", async (reason, lines) => {
      const { report, request, text } = await read({ state: "let_go", reason });
      expect(request).toMatchObject({ body: { observeFirstPrompt: true } });
      expect(request.requiredCapabilities).toContain(CAPABILITY);
      expect(report.launch.firstPrompt).toEqual({ state: "let_go", reason });
      // Beside the old receipt, which stays as it was.
      expect(text).toContain(RECEIPT);
      expect(text).toContain(`\n${lines.join("\n")}\n`);
    });

    it("says that it still holds it, that it typed it, or that nobody can tell", async () => {
      const held = await read({ state: "held" });
      expect(held.text).toContain("First prompt: Dure still holds it and types it once the agent can take it.\n");
      const written = await read({ state: "written" });
      expect(written.text).toContain("First prompt: it has been typed into the agent's terminal since.\n");
      for (const { text } of [held, written]) expect(text).not.toContain("Send it again");
      const unknown = await read({ state: "unknown" });
      expect(unknown.report.launch.firstPrompt).toEqual({ state: "unknown" });
      expect(unknown.text).toContain(`codex-1 may not have received its first prompt. You can send it again.\n${SEND}\n`);
      expect(unknown.text).not.toContain("didn't get");
    });

    it.each([[undefined], [null], ["let_go"], [{ state: "handed_over" }], [{ state: "let_go" }],
      [{ state: "let_go", reason: "moon_phase" }], [{ state: "let_go", reason: ["person_prompt"] }]])(
      "shows what it always did for an answer it doesn't know: %j", async (firstPrompt) => {
        const { report, text } = await read(firstPrompt);
        expect(report.ok).toBe(true);
        expect(report.launch).not.toHaveProperty("firstPrompt");
        expect(text).toContain(RECEIPT);
        expect(text).not.toMatch(/first prompt|Send it again/iu);
      });

    it("asks nothing new of an older backend", async () => {
      const { report, request } = await read(undefined, { capabilities: [] });
      expect(request.body).not.toHaveProperty("observeFirstPrompt");
      expect(request.requiredCapabilities).toEqual(["agent_spawn.status"]);
      expect(report.launch).toMatchObject({ state: "prompt_delivery_uncertain" });
      expect(report.launch).not.toHaveProperty("firstPrompt");
    });
  });

  it("reads no receipt for a launch that succeeded", async () => {
    const succeeded = succeededNativeReceipt();
    const f = shown(succeeded, { runtime: launchedRuntime(succeeded) });
    const report = await f.collect();
    expect(report).not.toHaveProperty("launch");
    expect(f.operations()).not.toContain("agent_spawn.status");
    expect(formatRunsCommand(report)).not.toContain("Launch:");
  });

  it("says when the Agent was last started and by what (#3249)", async () => {
    const launched = succeededNativeReceipt();
    const line = async (lastStart) => {
      const runtime = launchedRuntime(launched);
      Object.assign(runtime.projectionContext, { lastStart });
      const text = formatRunsCommand(await shown(launched, { runtime }).collect(), 3 * 60 * 60 * 1000);
      return text.split("\n").filter((each) => each.startsWith("Last started: "));
    };
    const at = "1970-01-01T01:00:00.000Z";
    const atMs = 60 * 60 * 1000;
    expect(await line({ cause: "request", atMs })).toEqual([`Last started: 2h ago (${at}), by a request from the app, a phone or the CLI`]);
    expect(await line({ cause: "account_recovery", atMs })).toEqual([`Last started: 2h ago (${at}), by account recovery`]);
    expect(await line({ cause: "message", atMs })).toEqual([`Last started: 2h ago (${at}), by a message that waited for it`]);
    expect(await line({ cause: "schedule", atMs })).toEqual([`Last started: 2h ago (${at}), by a schedule`]);
    expect(await line({ cause: "update", atMs })).toEqual([`Last started: 2h ago (${at}), by Dure, to move it to an updated version`]);
    expect(await line({ cause: "unexpected_stop", atMs })).toEqual([`Last started: 2h ago (${at}), by Dure, because its process had stopped`]);
    // A newer backend's cause, a backend that records none, and a time no calendar holds.
    expect(await line({ cause: "tide", atMs })).toEqual([]);
    expect(await line(undefined)).toEqual([]);
    expect(await line({ cause: "schedule", atMs: Number.MAX_SAFE_INTEGER })).toEqual([]);
  });

  it("still says the listed launch state when the receipt can't be read", async () => {
    const failing = shown(loginRefused(), { status: () => {
      throw new BackendTransportError("backend_transport_timeout");
    } });
    const report = await failing.collect();
    expect(report).toMatchObject({ ok: true, launch: { state: "retry_required" },
      launchError: { code: "backend_transport_timeout" } });
    const text = formatRunsCommand(report);
    expect(text).toContain("Launch: retry_required; its stage and error could not be read now (backend_transport_timeout)\n");
    expect(commands(text)).toEqual([]);
  });
});

it("lists a lost first prompt beside the original launch state", async () => {
  const receipt = trustGatedNativeReceipt();
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const f = shown(receipt, { runtime: launchedRuntime(receipt), status: () => ({ result: { schemaVersion: 1, receipt, firstPrompt } }) });
  const report = await f.collect("list", { rest: ["list"] }, { capabilities: ["agent_spawn.first_prompt.v1"] });
  expect(report.runs[0]).toMatchObject({ launchState: "prompt_delivery_uncertain", firstPrompt });
  report.runs.push(...["written", "held", "unknown"].map(state => ({ ...report.runs[0], name: state, firstPrompt: { state } })));
  const lines = formatRunsCommand(report).split("\n");
  expect(lines.slice(0, 5).every(line => line.includes("\t"))).toBe(true);
  expect(lines.join("\n")).not.toContain("First prompt:");
  expect(lines.join("\n")).toContain("may not have received");
  expect(formatRunsCommand(report)).toContain("Dure couldn't type it");
  expect(formatRunsCommand(report)).toContain("dure send");
});

it("does not suggest resending a lost first prompt while the agent works", async () => {
  const receipt = trustGatedNativeReceipt();
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const f = shown(receipt, { runtime: launchedRuntime(receipt), status: () => ({
    result: { schemaVersion: 1, receipt, firstPrompt, settlement: { state: "working" } },
  }) });
  const report = await f.collect("list", { rest: ["list"] }, { capabilities: ["agent_spawn.first_prompt.v1"] });
  expect(report.runs[0].firstPrompt).toEqual(firstPrompt);
  expect(formatRunsCommand(report)).not.toContain("dure send");
});

it("offers to send a lost first prompt again only while the start still needs it", async () => {
  const receipt = trustGatedNativeReceipt();
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const status = () => ({ result: { schemaVersion: 1, receipt, firstPrompt, settlement: { state: "launch_failed" } } });
  const f = shown(receipt, { runtime: launchedRuntime(receipt), status });
  for (const action of ["show", "list"]) {
    const report = await f.collect(action, action === "list" ? { rest: ["list"] } : {}, { capabilities: ["agent_spawn.first_prompt.v1"] });
    expect(formatRunsCommand(report)).toContain("dure send");
  }
});

it.each(["unavailable", "working", "turn_completed"])("does not invite a resend on an unknown start while %s", async state => {
  const receipt = trustGatedNativeReceipt();
  const firstPrompt = { state: "unknown", settlement: { state } };
  const f = shown(receipt, { runtime: launchedRuntime(receipt), status: () => ({ result: { schemaVersion: 1, receipt, firstPrompt } }) });
  for (const action of ["list", "show"]) {
    const report = await f.collect(action, action === "list" ? { rest: ["list"] } : {}, { capabilities: ["agent_spawn.first_prompt.v1"] });
    expect(formatRunsCommand(report)).not.toMatch(/send it again|dure send/i);
    expect((report.runs?.[0] ?? report.launch).settlement).toEqual({ state });
  }
});
