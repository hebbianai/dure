// `dure runs resume --conversation` keeps the Agent that has the conversation
// (#2385): the same Agent gets a new session, never another Agent unasked.
import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { CONVERSATION_RESOLVE_CAPABILITY } from "../cli/lib/conversation-holders.mjs";
import { NATIVE_SESSION_RESOLVE_CAPABILITY } from "../cli/lib/run-agent-selection.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions, runsCommandExitCode } from "../cli/lib/runs-command.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const CONVERSATION = "conversation-1";
const ONLY_IF_ENDED = "agent_runtime.transition.only_if_ended.v1";
const HOST = { host_instance_id: "host-1", terminal_epoch: "terminal-1" };
const account = { schemaVersion: 1, providerId: "claude", referenceId: "acc-2", credentialGeneration: "generation-2" };

function fakeClock() {
  let time = 0;
  return { now: () => time, pause: async (ms) => { time += Math.max(1, ms); } };
}

/** A lead on its own account whose session is as `health` says, on a backend
 * that recorded that the Agents `holders` have the conversation. `ran` is what
 * Hmux says the lead's session runs or ran: `this` conversation, `another` or
 * `unknown`. `sessions` adds other sessions, each with the Agent bound to it. */
function fixture({ health = "exited", ran = "this", holders = ["lead"], sessions = [], removed = [],
  // As a current backend, which also keeps a change for its Agent's rest (#3902).
  capabilities = [CONVERSATION_RESOLVE_CAPABILITY, NATIVE_SESSION_RESOLVE_CAPABILITY, ONLY_IF_ENDED, "account_recovery.v1",
    "agent_runtime.transition.at_rest.v1"],
  transport = { kind: "local" }, replayed = false, held, lookupError, switchErrors = [], listed = [], current,
  // How many reads of the runtime find the session at work: a switch that asks to wait is kept for that long.
  works = 0, signal } = {}) {
  const receipt = succeededNativeReceipt();
  const session = receipt.completed.find((entry) => entry.stage === "runtime_launch").evidence.session;
  const runtime = { schemaVersion: 1, state: "stable", receipt: { schemaVersion: 1, agentId: "lead", selectionRevision: 1,
    providerId: "claude", providerConversationRef: CONVERSATION, executionProfile: { kind: "provider_default" },
    permissionMode: receipt.plan.request.permissionMode, authority: { interactionProfile: "native_cli", authority: {
      ...session, hostInstanceId: HOST.host_instance_id, terminalEpoch: HOST.terminal_epoch, runtimeWorkspaceId: "workspace-1",
      binding: { agentId: "lead", sessionId: "session-1", runtimeKindId: "runtime.hmux", providerConversationId: CONVERSATION },
    } } }, projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
      agent: { agentId: "lead", providerId: "claude", workspaceId: "workspace-1" },
      workspace: { workspaceId: "workspace-1", projectId: "project-1", rootPath: "/repo/.worktrees/lead" },
      project: { projectId: "project-1", rootPath: "/repo" } } };
  const observed = () => structuredClone(current?.(runtime) ?? runtime);
  let switched = false;
  let kept;
  const switchTo = (target) => {
    switched = true;
    Object.assign(runtime.receipt, { selectionRevision: runtime.receipt.selectionRevision + 1, executionProfile: target });
  };
  const sent = [];
  const native = [];
  const requestBackend = vi.fn(async (_profile, request) => {
    sent.push(request);
    const missing = request.requiredCapabilities?.find((name) => name.endsWith(".v1") && !capabilities.includes(name));
    if (missing) throw new BackendTransportError("backend_transport_capability_missing", missing);
    if (lookupError && request.operation === CONVERSATION_RESOLVE_CAPABILITY) throw lookupError;
    switch (request.operation) {
      case CONVERSATION_RESOLVE_CAPABILITY: return { result: { schemaVersion: 1, complete: holders.length <= 8,
        agents: holders.slice(0, 8).map((agentId) => ({ agentId, ended: false,
          session: agentId === "lead" ? { sessionId: "session-1", workspaceId: "workspace-1" } : null })) } };
      case NATIVE_SESSION_RESOLVE_CAPABILITY: {
        const { sessionId } = request.body;
        const bound = runtime.receipt.authority.authority?.binding.sessionId;
        const owners = [...(sessionId === bound ? ["lead"] : []), ...sessions.filter((session) =>
          session.sessionId === sessionId && session.agentId).map(({ agentId }) => agentId)];
        return { result: { schemaVersion: 1, sessionId, workspaceId: null, complete: true,
          agents: owners.map((agentId) => ({ agentId, workspaceId: "workspace-1", bindingGeneration: 1 })) } };
      }
      case "agent_runtime.projection.inspect": {
        if (removed.includes(request.body.agentId)) return { result: { schemaVersion: 1, state: "closed", stage: "stopped",
          agentId: request.body.agentId, closedBy: "agent_removal", operationId: "close-1",
          source: { selectionRevision: 1, interactionProfile: "native_cli" }, projectionContext: runtime.projectionContext } };
        const { agentId } = request.body;
        const bound = sessions.find((session) => session.agentId === agentId)?.sessionId ?? "session-1";
        // The session rests, and its backend makes the switch it kept.
        if (kept && agentId === "lead" && (works -= 1) <= 0) {
          switchTo(kept.target);
          kept = undefined;
        }
        if (kept && agentId === "lead") return { result: { ...observed(), atRest: kept.change } };
        return { result: agentId === "lead" ? observed() : JSON.parse(JSON.stringify(observed())
          .replaceAll('"lead"', JSON.stringify(agentId)).replaceAll('"session-1"', JSON.stringify(bound))) };
      }
      case "provider_recovery.get": return { result: { schemaVersion: 1, profiles: [account],
        policy: { accounts: [{ name: "Second", profile: account }] } } };
      case "agent_runtime.native_rehost.reconcile":
        runtime.receipt.selectionRevision += 1;
        runtime.receipt.authority.authority.binding.sessionId = "session-2";
        runtime.receipt.providerConversationRef = CONVERSATION;
        return { result: { schemaVersion: 1, receipt: structuredClone(runtime.receipt) } };
      case "agent_runtime.transition": {
        const code = switchErrors.shift();
        if (code) throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
        const { atRest, targetExecutionProfile: target } = request.body;
        // One request takes back the change that waits, and a session at work keeps one that asks to wait (#3902).
        if (kept && atRest?.replaces === kept.change.changeId && !target) kept = undefined;
        else if (atRest && works > 0) {
          kept = { target, change: { changeId: "change-1", askedRevision: request.body.expectedSourceRevision,
            choice: { account: { id: target.reference_id } }, askedAtMs: 0, deadlineMs: atRest.withinMs } };
          return { result: { schemaVersion: 1, atRest: kept.change, reasonCode: "agent_working" } };
        } else switchTo(target);
        return { result: { schemaVersion: 1, receipt: structuredClone(runtime.receipt) } };
      }
      default: throw new Error(`Unexpected operation: ${request.operation}`);
    }
  });
  const run = vi.fn(async (argv) => {
    native.push(argv);
    const value = (flag) => argv[argv.indexOf(flag) + 1];
    if (argv[2] === "session" && argv[3] === "conversation") {
      if (ran === null) return { kind: "nonzero", stderr: "error: unrecognized subcommand 'conversation'" };
      const restarted = switched || native.some((line) => line[1] === "managed-rehost-start");
      return { kind: "success", stdout: JSON.stringify({ schema: "hmux-conversation-sessions-v1", schemaVersion: 1, complete: true,
        sessions: [...(health === "missing" ? [] : [{ sessionId: "session-1", workspaceId: "workspace-1",
          health: restarted ? "exited" : health, conversation: ran }]),
        ...sessions.map(({ agentId: _agentId, ...session }) => ({ workspaceId: "workspace-1", conversation: "this", ...session }))] }) };
    }
    if (argv[2] === "session" && argv[3] === "show") {
      if (health === "missing") return { kind: "nonzero", stderr: `hmux: error: Hmux session "${argv[4]}" was not found` };
      // A restarted or switched Agent runs in another session, which answers.
      const now = switched || native.some((line) => line[1] === "managed-rehost-start") ? "healthy" : health;
      if (now === "unreadable") return { kind: "timeout" };
      return { kind: "success", stdout: JSON.stringify({ health: now, ...HOST }) };
    }
    if (argv[1] === "capabilities") return { kind: "success", stdout: JSON.stringify({ schemaVersion: 1,
      capabilities: ["managed_rehost_host_absent_start_v1"] }) };
    const source = { sessionId: value("--session"), workspaceId: value("--workspace") };
    if (argv[1] === "managed-rehost-resolve") return { kind: "success", stdout: JSON.stringify({
      schema: "hmux-managed-rehost-resolution-v1", schemaVersion: 1, ...(held
        ? { state: "resolved", operationIds: ["held-1"], sourceGeneration: source,
          currentGeneration: { ...source, sessionId: "session-2" } }
        : { state: "not_found", source }) }) };
    if (argv[1] === "managed-rehost-start" || argv[1] === "managed-rehost-reconcile") return { kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1",
      schemaVersion: 1, operationId: value("--operation-id"), replayed, sourceStopReceipt: source,
      replacementReceipt: { sessionId: "session-2", workspaceId: source.workspaceId } }) };
    throw new Error(`Unexpected native command: ${argv.join(" ")}`);
  });
  const backend = { profile: { id: "local", transport, expected: { capabilities } } };
  const clock = fakeClock();
  const resume = (...args) => collectRunsCommand({ requestBackend, resolveBackend: async () => backend, command: "hmux", run,
    settle: { now: clock.now, sleep: clock.pause }, now: clock.now, pause: clock.pause, currentDirectory: () => "/elsewhere",
    loadRegistry: () => ({ state: "available", agents: listed }), signal,
    errorOutput: () => {}, opts: parseRunsOptions(["resume", "--conversation", CONVERSATION, "--provider", "claude", ...args]) });
  const operations = () => sent.map(({ operation }) => operation);
  return { resume, sent, native, operations, runtime,
    changes: () => [...operations().filter((operation) => /transition|reconcile|spawn/.test(operation)),
      ...native.filter((argv) => argv[1] === "managed-rehost-start").map(() => "rehost")] };
}
const result = (report) => report.conversationResume;

describe("resume --conversation keeps the Agent that has the conversation", () => {
  it("refuses a superseded Agent even when the local session list misses the holder", async () => {
    const f = fixture();
    f.runtime.supersededBy = { agentId: "current", name: "New lead" };
    for (const flags of [[], ["--confirm-restart"]]) {
      const report = await f.resume("--agent", "lead", ...flags);
      expect(result(report)).toMatchObject({ ok: false, supersededBy: f.runtime.supersededBy,
        error: { code: "conversation_session_running" } });
      expect(formatRunsCommand(report)).toContain("New lead [current]");
      expect(formatRunsCommand(report)).not.toContain("--confirm-restart");
      expect(JSON.stringify(report)).not.toContain("--confirm-restart");
    }
    expect(f.changes()).toEqual([]);
  });

  it("gives an ended Agent a new session on the account asked for, and only if it has ended", async () => {
    const f = fixture();
    const preview = await f.resume("--account", "acc-2");
    expect(result(preview)).toMatchObject({ ok: true, state: "preview", agentId: "lead", keepsAgent: true, moves: true,
      account: "Second", execution: "not_requested" });
    expect(f.changes()).toEqual([]);
    const { apply } = result(preview).continuation;
    expect(apply).toEqual(["runs", "resume", "--conversation", CONVERSATION, "--provider", "claude", "--agent", "lead",
      "--account", "acc-2", "--confirm-restart", "--backend", "local", "--json"]);
    const text = formatRunsCommand(preview);
    expect(text).toContain("Agent: lead has this conversation and keeps it");
    expect(text).toContain("Apply gives the same Agent a new session on account Second.");
    expect(text).toContain("--agent lead --account acc-2 --confirm-restart");

    const applied = await f.resume(...apply.slice(6, -3));
    expect(result(applied)).toMatchObject({ ok: true, state: "completed", agentId: "lead" });
    expect(f.changes()).toEqual(["agent_runtime.transition"]);
    const transition = f.sent.find(({ operation }) => operation === "agent_runtime.transition");
    expect(transition.requiredCapabilities).toContain(ONLY_IF_ENDED);
    expect(transition.body).toMatchObject({ agentId: "lead", onlyIfEnded: true, expectedSourceRevision: 1,
      targetExecutionProfile: { reference_id: "acc-2" } });
    expect(formatRunsCommand(applied)).toContain("lead: account Second (completed)");
  });

  it.each([[], ["--account", "default"]])("restarts it on its own account the way runs resume AGENT does (%s)", async (...args) => {
    const f = fixture();
    expect(result(await f.resume(...args))).toMatchObject({ ok: true, state: "preview", agentId: "lead" });
    expect(f.changes()).toEqual([]);
    expect(result(await f.resume(...args, "--confirm-restart"))).toMatchObject({ ok: true, state: "completed" });
    expect(f.changes()).toEqual(["agent_runtime.native_rehost.reconcile", "rehost"]);
  });

  it.each([[[]], [["--account", "acc-2"]]])("leaves a session that still runs alone, idle or not (%j)", async (args) => {
    const f = fixture({ health: "healthy" });
    const report = await f.resume(...args, "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, state: "refused", error: { code: "rehost_source_running" } });
    expect(formatRunsCommand(report)).toContain(`Change its account: dure runs switch-account lead --account ${args[1] ?? "ACCOUNT"}`);
    expect(runsCommandExitCode(report)).toBe(2);
    expect(f.changes()).toEqual([]);
  });

  it("restarts nothing when Hmux can't show that the session has ended", async () => {
    const f = fixture({ health: "unreadable" });
    expect(result(await f.resume("--confirm-restart"))).toMatchObject({ ok: false, state: "refused",
      error: { code: "rehost_source_unobserved" } });
    expect(f.changes()).toEqual([]);
    // For another account its backend asks the Host itself.
    const preview = await f.resume("--account", "acc-2");
    expect(formatRunsCommand(preview)).toContain("Only its backend can tell whether its session has ended. Apply refuses one that still runs.");
  });

  it("restarts one stopped through Dure, on its own account or another", async () => {
    const current = (runtime) => runtime.receipt.selectionRevision > 1 ? runtime : { schemaVersion: 1, state: "closed", agentId: "lead",
      stage: "stopped", closedBy: "stop", operationId: "close-1", source: { selectionRevision: 1, interactionProfile: "native_cli" },
      projectionContext: runtime.projectionContext };
    for (const [args, target] of [[[], undefined], [["--account", "acc-2"], { reference_id: "acc-2" }]]) {
      const f = fixture({ current });
      const preview = await f.resume(...args);
      expect(formatRunsCommand(preview)).toContain("This Agent is stopped.");
      expect(result(await f.resume(...args, "--confirm-restart"))).toMatchObject({ ok: true, state: "completed", agentId: "lead" });
      expect(f.changes()).toEqual(["agent_runtime.transition"]);
      const { body } = f.sent.find(({ operation }) => operation === "agent_runtime.transition");
      expect(body).toMatchObject({ agentId: "lead", expectedSourceRevision: 1,
        ...(target ? { onlyIfEnded: true, targetExecutionProfile: target } : {}) });
    }
  });

  it("names the switch for a Chat Agent that was not stopped, and takes its own Hmux session for its own", async () => {
    const f = fixture({ ran: "unknown", sessions: [{ sessionId: "relay-1", health: "healthy" }], current: (runtime) => ({ ...runtime, receipt: { ...runtime.receipt, authority: {
      interactionProfile: "structured_protocol", binding: { schemaVersion: 1, interactionSessionId: "chat-1", agentId: "lead",
        providerId: "claude", executionProfile: { kind: "provider_default" }, providerConversationRef: CONVERSATION,
        runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" }, timelineEpoch: "timeline-1",
        bindingRevision: 1, historyComplete: true, createdAtMs: 1, updatedAtMs: 1 } } } }) });
    const report = await f.resume("--account", "acc-2");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "conversation_chat_not_stopped" } });
    expect(formatRunsCommand(report)).toContain("Change its account: dure runs switch-account lead --account acc-2");
    expect(result(await f.resume())).toMatchObject({ ok: true, state: "preview", agentId: "lead" });
  });

  it("does not take the terminal an Agent left for Chat as its conversation", async () => {
    const f = fixture({ holders: [], current: (runtime) => ({ ...runtime, receipt: { ...runtime.receipt,
      providerConversationRef: "conversation-9", authority: { interactionProfile: "structured_protocol", binding: { schemaVersion: 1,
        interactionSessionId: "chat-1", agentId: "lead", providerId: "claude", executionProfile: { kind: "provider_default" },
        providerConversationRef: "conversation-9", runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
        timelineEpoch: "timeline-1", bindingRevision: 1, historyComplete: true, createdAtMs: 1, updatedAtMs: 1 } } } }) });
    expect(result(await f.resume("--agent", "lead", "--confirm-restart")))
      .toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
    expect(f.changes()).toEqual([]);
  });

  it("answers a repeated Apply that the Agent already runs, and starts nothing again", async () => {
    const f = fixture({ health: "healthy" });
    for (const args of [["--agent", "lead"], ["--agent", "lead", "--account", "default"]]) {
      const report = await f.resume(...args, "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: true, state: "unchanged" });
      expect(formatRunsCommand(report)).toContain("It already runs as asked, so nothing was started.");
      expect(runsCommandExitCode(report)).toBe(0);
    }
    // Asked for another account, it is not there yet.
    expect(result(await f.resume("--agent", "lead", "--account", "acc-2", "--confirm-restart")))
      .toMatchObject({ ok: false, error: { code: "rehost_source_running" } });
    expect(f.changes()).toEqual([]);
  });

  it("says to continue a hibernated Agent first when another account is asked for", async () => {
    const f = fixture({ current: (runtime) => ({ schemaVersion: 1, state: "transitioning", agentId: "lead",
      projectionContext: runtime.projectionContext, operationId: "sleep-1", stage: "source_stopped", journalRevision: 3,
      targetInteractionProfile: "native_cli", targetExecutionProfile: { kind: "provider_default" },
      deferredTarget: { state: "waiting" } }) });
    expect(result(await f.resume())).toMatchObject({ ok: true, state: "preview", agentId: "lead" });
    const report = await f.resume("--account", "acc-2", "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    expect(formatRunsCommand(report)).toContain("Continue it on its own account first: dure runs resume lead");
    expect(f.changes()).toEqual([]);
  });

  it("prints next commands for the backend that was chosen", async () => {
    const f = fixture({ health: "healthy" });
    expect(formatRunsCommand(await f.resume("--account", "acc-2", "--backend", "devbox")))
      .toContain("dure runs switch-account lead --account acc-2 --backend devbox");
    const several = fixture({ holders: ["lead", "lead-2"] });
    expect(formatRunsCommand(await several.resume("--backend", "devbox"))).toContain("--agent lead-2 --backend devbox");
  });

  it("names the Agent as the app lists it, and applies to its exact ID", async () => {
    const f = fixture({ listed: [{ id: "lead", name: "planner", project: "app", sessionId: "session-1" }] });
    const text = formatRunsCommand(await f.resume());
    expect(text).toContain("Agent: planner has this conversation and keeps it");
    expect(text).toContain("--agent lead --confirm-restart");
  });

  it("reports the backend's refusal when only the backend can tell that it still runs", async () => {
    const f = fixture({ transport: { kind: "ssh" }, switchErrors: ["agent_runtime_source_not_ended"] });
    const report = await f.resume("--account", "acc-2", "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, state: "refused" });
    const text = formatRunsCommand(report);
    expect(text).toContain("The backend did not find lead's session ended, so nothing was stopped or switched.");
    expect(text).not.toContain("--only-if-ended");
  });

  it("names the computer to run on when only that one can restart the Agent", async () => {
    const f = fixture({ transport: { kind: "ssh" }, listed: [{ id: "lead", name: "planner", project: "app", sessionId: "session-1" }] });
    const report = await f.resume("--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "rehost_preview_local_only" } });
    // By its exact ID, which that host knows, also when the app lists a name here.
    expect(formatRunsCommand(report)).toContain(
      `Run this on that host: dure runs resume --conversation ${CONVERSATION} --provider claude --agent lead`);
    expect(f.changes()).toEqual([]);
  });

  it("refuses several Agents on one conversation and lists them", async () => {
    const f = fixture({ holders: ["lead", "lead-2"] });
    const report = await f.resume("--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "conversation_agents_ambiguous" },
      candidates: [{ agentId: "lead" }, { agentId: "lead-2" }] });
    // The command it prints continues exactly that one, and leaves it alone if it runs.
    expect(formatRunsCommand(report)).toContain(
      `dure runs resume --conversation ${CONVERSATION} --provider claude --agent lead-2`);
    expect(f.changes()).toEqual([]);
    expect(result(await f.resume("--agent", "lead", "--confirm-restart"))).toMatchObject({ ok: true, agentId: "lead" });
  });

  it("starts nothing beside a session that runs the conversation for another Agent or for none", async () => {
    const other = fixture({ sessions: [{ sessionId: "session-9", health: "healthy", agentId: "lead-2" }] });
    expect(result(await other.resume("--confirm-restart"))).toMatchObject({ error: { code: "conversation_agents_ambiguous" } });
    const report = await other.resume("--agent", "lead", "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "conversation_session_running" } });
    expect(result(report).error.message).toContain("session-9");
    expect(other.changes()).toEqual([]);
  });

  it.each([["--name", "other"], ["--project", "project-2"], ["--worktree", "/repo/.worktrees/other"], ["--path", "/other"]])(
    "refuses %s %s, which another Agent would need", async (...args) => {
      const f = fixture();
      const report = await f.resume(...args, "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: false, agentId: "lead", error: { code: "conversation_has_agent" } });
      expect(result(report).error.message).toContain("--new-agent");
      expect(f.changes()).toEqual([]);
    });

  it.each([["--project", "project-1", "--worktree", "/repo/.worktrees/lead"], ["--path", "/repo"], ["--path", "/repo/src/lib"],
    ["--path", "/repo/.worktrees/lead/src"]])("takes the Agent's own project and folder (%s %s)", async (...args) => {
    const f = fixture();
    const report = await f.resume(...args);
    expect(result(report)).toMatchObject({ ok: true, state: "preview", agentId: "lead" });
  });

  it.each([[["lead-2"]], [["lead"]], [[]]])("refuses an Apply whose Agent went on elsewhere (%j)", async (holders) => {
    const f = fixture({ holders, ran: "another" });
    const report = await f.resume("--agent", "lead", "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
    expect(f.changes()).toEqual([]);
  });

  it("starts nothing when the lookup fails, and says why as other requests do", async () => {
    const f = fixture({ lookupError: new BackendTransportError("backend_transport_unavailable") });
    const report = await f.resume("--confirm-restart");
    expect(report).toMatchObject({ ok: false, error: { code: "backend_transport_unavailable" } });
    expect(f.operations()).toEqual([CONVERSATION_RESOLVE_CAPABILITY]);
    const odd = fixture({ holders: ["not an id"] });
    expect(await odd.resume("--confirm-restart")).toMatchObject({ ok: false, error: { code: "runs_response_invalid" } });
    expect(odd.changes()).toEqual([]);
  });

  /** The backend recorded no conversation of the lead, or an older one. */
  const notRecorded = (recorded, options = {}) => ({ holders: [], current: (runtime) => {
    const now = structuredClone(runtime);
    if (now.receipt.selectionRevision === 1) now.receipt.providerConversationRef = recorded;
    return now;
  }, ...options });

  it.each([[undefined], ["conversation-before-clear"]])("finds it by its own session when the backend recorded %s", async (recorded) => {
    const same = fixture(notRecorded(recorded));
    expect(result(await same.resume())).toMatchObject({ ok: true, state: "preview", agentId: "lead" });
    expect(result(await same.resume("--confirm-restart"))).toMatchObject({ ok: true, state: "completed", agentId: "lead" });
    expect(same.changes()).toEqual(["agent_runtime.native_rehost.reconcile", "rehost"]);
    // The restart is fenced to this conversation.
    const started = same.native.find((argv) => argv[1] === "managed-rehost-start");
    expect(started.slice(started.indexOf("--expected-conversation")).slice(0, 2)).toEqual(["--expected-conversation", CONVERSATION]);
    expect(started).not.toContain("--require-host-absent");
    // The backend learns the conversation from the restart, and can then move it.
    const moved = fixture(notRecorded(recorded));
    expect(result(await moved.resume("--account", "acc-2", "--confirm-restart")))
      .toMatchObject({ ok: true, state: "completed", agentId: "lead", account: "Second" });
    expect(moved.changes()).toEqual(["agent_runtime.native_rehost.reconcile", "agent_runtime.transition", "rehost"]);
  });

  it("leaves one alone that runs it, though the backend recorded nothing", async () => {
    const f = fixture(notRecorded(undefined, { health: "healthy" }));
    const report = await f.resume("--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, agentId: "lead", error: { code: "rehost_source_running" } });
    expect(f.changes()).toEqual([]);
  });

  it("says that an Agent stopped before its conversation was recorded can't go on with it", async () => {
    const f = fixture({ holders: [], current: (runtime) => ({ schemaVersion: 1, state: "closed", agentId: "lead", stage: "stopped",
      closedBy: "stop", operationId: "close-1", source: { selectionRevision: 1, interactionProfile: "native_cli" },
      projectionContext: runtime.projectionContext }) });
    const report = await f.resume("--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, agentId: "lead", error: { code: "conversation_agent_stopped" } });
    expect(result(report).error.message).toContain("--new-agent");
    expect(f.changes()).toEqual([]);
  });

  it("does not take a removed Agent for its holder by the session it left", async () => {
    const f = fixture({ holders: [], removed: ["lead"] });
    const report = await f.resume("--agent", "lead", "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
    expect(f.changes()).toEqual([]);
  });

  it("takes the person's word for an Agent lost in a reboot before anything recorded its conversation", async () => {
    const f = fixture(notRecorded(undefined, { health: "stale_transport", ran: "unknown" }));
    // It says that this is all it goes by, and never that the Agent has it.
    const text = formatRunsCommand(await f.resume("--agent", "lead"));
    expect(text).toContain("Nothing recorded which conversation it ran: this goes by your word that it was this one.");
    expect(text).not.toContain("has this conversation");
    const report = await f.resume("--agent", "lead", "--confirm-restart");
    expect(result(report)).toMatchObject({ ok: true, state: "completed", agentId: "lead" });
    const started = f.native.find((argv) => argv[1] === "managed-rehost-start");
    expect(started).toEqual(expect.arrayContaining(["--require-host-absent", "--expected-conversation", CONVERSATION]));
    // Not for one that is known to have run another conversation, or that another Agent has.
    for (const options of [{ ran: "another" }, { holders: ["lead-2"] }]) {
      const other = fixture(notRecorded(undefined, { health: "stale_transport", ran: "unknown", ...options }));
      expect(result(await other.resume("--agent", "lead", "--confirm-restart")))
        .toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
      expect(other.changes()).toEqual([]);
    }
  });

  it("finishes a restart whose publication was lost, though nothing recorded the conversation", async () => {
    const f = fixture(notRecorded(undefined, { held: true, sessions: [{ sessionId: "session-2", health: "healthy" }] }));
    expect(result(await f.resume("--agent", "lead", "--confirm-restart"))).toMatchObject({ ok: true, state: "completed" });
    expect(f.changes()).toEqual(["agent_runtime.native_rehost.reconcile"]);
  });

  it("goes by what the backend recorded when Hmux can't say", async () => {
    const f = fixture({ ran: null });
    expect(result(await f.resume("--confirm-restart"))).toMatchObject({ ok: true, state: "completed", agentId: "lead" });
  });

  it("says when Hmux lost the session, instead of starting another Agent", async () => {
    const f = fixture({ health: "missing" });
    const report = await f.resume("--confirm-restart");
    expect(result(report)).toMatchObject({ ok: false, error: { code: "rehost_source_session_missing" } });
    expect(result(report).error.message).toContain("dure runs resume --conversation conversation-1 --provider claude " +
      "--new-agent --project project-1 --worktree /repo/.worktrees/lead");
    expect(f.changes()).toEqual([]);
  });

  describe("after a reboot", () => {
    it("restores it on its own account", async () => {
      const f = fixture({ health: "stale_transport" });
      const report = await f.resume("--confirm-restart");
      expect(result(report)).toMatchObject({ ok: true, state: "completed" });
      expect(f.changes()).toEqual(["agent_runtime.native_rehost.reconcile", "rehost"]);
      const started = f.native.find((argv) => argv[1] === "managed-rehost-start");
      expect(started).toEqual(expect.arrayContaining(["--require-host-absent", "--expected-conversation", CONVERSATION]));
    });

    it("restores it first, then moves it to the account asked for once it is idle", async () => {
      const f = fixture({ health: "stale_transport", switchErrors: ["agent_runtime_source_busy"] });
      const preview = await f.resume("--account", "acc-2");
      expect(formatRunsCommand(preview)).toContain("It is restored on its own account first, and moves once it is idle.");
      const report = await f.resume("--account", "acc-2", "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: true, state: "completed", account: "Second" });
      const switches = f.sent.filter(({ operation }) => operation === "agent_runtime.transition");
      expect(switches).toHaveLength(2);
      // The restored session runs by now, and this command started it.
      expect(switches.map(({ body }) => body.onlyIfEnded)).toEqual([undefined, undefined]);
      expect(switches[1].body.expectedSourceRevision).toBe(2);
    });

    it("has the backend keep the move while the restored session works, and reports it once it is made (#3902)", async () => {
      const f = fixture({ health: "stale_transport", works: 3 });
      const report = await f.resume("--account", "acc-2", "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: true, state: "completed", account: "Second" });
      // One request: the backend makes the move when the session rests, within the two minutes this command waits.
      const switches = f.sent.filter(({ operation }) => operation === "agent_runtime.transition");
      expect(switches).toHaveLength(1);
      expect(switches[0].body).toMatchObject({ expectedSourceRevision: 2, atRest: { withinMs: 120_000 },
        targetExecutionProfile: { reference_id: "acc-2" } });
      expect(f.runtime.receipt.executionProfile).toMatchObject({ reference_id: "acc-2" });
    });

    it.each([
      ["runs out after two minutes", 124],
      ["is interrupted", 130],
    ])("takes the move back when the wait for the restored session %s, so it is not made later (#3902)", async (_case, exitCode) => {
      const stop = new AbortController();
      // Ctrl-C comes while the command reads the runtime, after the backend kept the move.
      const asked = () => f.sent.some(({ body }) => body?.atRest);
      const f = fixture({ health: "stale_transport", works: Infinity, ...(exitCode === 130
        ? { signal: stop.signal, current: () => { if (asked()) stop.abort(); } } : {}) });
      const report = await f.resume("--account", "acc-2", "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: false, state: "restored" });
      expect(runsCommandExitCode(report)).toBe(exitCode);
      const switches = f.sent.filter(({ operation }) => operation === "agent_runtime.transition");
      expect(switches).toHaveLength(2);
      expect(switches[1].body.atRest).toEqual({ replaces: "change-1" });
      expect(switches[1].body).not.toHaveProperty("targetExecutionProfile");
      expect(f.runtime.receipt.executionProfile).toEqual({ kind: "provider_default" });
      expect(formatRunsCommand(report)).toContain("It runs again on its own account. It did not move to account Second.");
    });

    it("sends no switch once the command was interrupted during the restart, also where the switch would not wait (#3902)", async () => {
      const stop = new AbortController();
      // Hmux already held this restart, so the move is asked only for an ended session, without a wait.
      const f = fixture({ health: "stale_transport", held: true, signal: stop.signal });
      stop.abort();
      const report = await f.resume("--account", "acc-2", "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: false, state: "restored" });
      expect(runsCommandExitCode(report)).toBe(130);
      expect(f.sent.filter(({ operation }) => operation === "agent_runtime.transition")).toHaveLength(0);
    });

    it.each([["that Hmux already held", { held: true }], ["that someone else started", { replayed: true }]])(
      "never stops a session from a restart %s", async (_case, options) => {
        const f = fixture({ health: "stale_transport", ...options, switchErrors: ["agent_runtime_source_not_ended"] });
        const report = await f.resume("--account", "acc-2", "--confirm-restart");
        expect(result(report)).toMatchObject({ ok: false, state: "restored" });
        const switches = f.sent.filter(({ operation }) => operation === "agent_runtime.transition");
        expect(switches.map(({ body }) => body.onlyIfEnded)).toEqual([true]);
        expect(formatRunsCommand(report)).toContain("It runs again on its own account. It did not move to account Second.");
      });

    it("says that it runs on its own account when the move did not happen", async () => {
      const f = fixture({ health: "stale_transport", switchErrors: ["agent_runtime_provider_preflight_failed"] });
      const report = await f.resume("--account", "acc-2", "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: false, state: "restored" });
      const text = formatRunsCommand(report);
      expect(text).toContain("It runs again on its own account. It did not move to account Second.");
      // Its runtime, read after that refusal, is as it was: nothing changed,
      // and the switch is named again (#2662, #2877).
      expect(text).toContain("agent_runtime_provider_preflight_failed: the backend rejected the request. " +
        "Nothing was stopped or switched.");
      expect(text).toContain("Retry once the session is idle: dure runs switch-account lead --account Second --confirm-restart");
      expect(text).not.toContain("may have happened");
    });

    it("says that the move waits, not that it did not happen, when Hmux cannot confirm the restored session stopped", async () => {
      const f = fixture({ health: "stale_transport", switchErrors: ["agent_runtime_stop_outcome_unknown"] });
      const report = await f.resume("--account", "acc-2", "--confirm-restart");
      expect(result(report)).toMatchObject({ ok: false, state: "waiting" });
      const text = formatRunsCommand(report);
      expect(text).toContain("Hmux could not confirm that the old session stopped, so the switch waits for it.");
      expect(text).not.toContain("It did not move to account Second.");
    });
  });
});
