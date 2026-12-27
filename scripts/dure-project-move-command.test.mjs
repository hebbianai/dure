import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it, expect, vi } from "vitest";
import { collectAgentProjectMove, formatAgentProjectMove } from "../cli/lib/agent-project-move-command.mjs";
import { collectRunsCommand, parseRunsOptions, runsCommandExitCode } from "../cli/lib/runs-command.mjs";
import { collectAgentRuntimeCommand, RUNTIME_HELP } from "../cli/lib/agent-runtime-command.mjs";
import { agentRuntimeBackendEnvelope, agentRuntimeProjectionContext, nativeRuntimeReceipt } from "../src/test/dureAgentRuntimeFixtures.ts";
import { installRemoteBackendFixture } from "./lib/dure-cli-ssh-fixture.mjs";
import { assertNoConversationProjectOptions } from "../cli/lib/conversation-project-options.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { dureCommandLine } from "../cli/lib/dure-command-line.mjs";
import { agentProjectMoveRefusalCodes } from "../cli/lib/contracts/agent-project-move.mjs";
import { MANAGED_REHOST_RUNNING_EXIT_CODE } from "../cli/lib/managed-rehost-named.mjs";

function fixture(profile = "native_cli") {
  const plan = { schemaVersion: 1, operationId: "move-1", idempotencyKey: "request-1",
    source: { agentId: "agent-1", providerId: "codex", interactionProfile: profile, revision: 7 }, targetInteractionProfile: profile,
    providerConversationRef: "conversation-1", sourceAuthority: { interactionProfile: profile, binding: { agentId: "agent-1", providerId: "codex", providerConversationRef: "conversation-1", interactionSessionId: "interaction-1" } }, workspaceMove: {
      sourceAgent: { agentId: "agent-1" }, sourceWorkspace: { workspaceId: "workspace-1", projectId: "old", rootPath: "/old" },
      targetProject: { projectId: "new" }, targetWorkspace: { projectId: "new", workspaceId: "new-workspace", rootPath: "/new" } } };
  const backend = { profile: { id: "remote-owner", transport: { kind: "ssh" } } };
  const requestBackend = vi.fn(async (_, request) => ({ result: request.operation.endsWith("preview.v1")
    ? { schemaVersion: 1, plan, requiresRestartConfirmation: true }
    : { schemaVersion: 1, receipt: { agentId: "agent-1", providerId: "codex", selectionRevision: 8, providerConversationRef: "conversation-1",
      authority: { interactionProfile: "native_cli", authority: { runtimeWorkspaceId: "new-workspace" } } } } }));
  return { agentId: "agent-1", projectId: "new", backend, requestBackend, plan };
}

describe("conversation project move command", () => {
  it.each(["native_cli", "structured_protocol"])("executes the %s repair command through the CLI with its source revision and unchanged credentials", async (profile) => {
    const f = fixture(profile);
    f.backend.profile.id = "remote-build";
    const preview = await collectAgentProjectMove(f);
    const root = mkdtempSync(join(tmpdir(), "dure-project-move-repair."));
    try {
      const retained = { kind: "credential_reference", reference_id: "retained-account", credential_generation: "generation-1" };
      const repair = profile === "native_cli" ? nativeRuntimeReceipt(retained, 8, "repair-1")
        : agentRuntimeBackendEnvelope().result.receipt;
      Object.assign(repair, { providerId: "codex", selectionRevision: 8, executionProfile: retained });
      if (profile === "structured_protocol") Object.assign(repair.authority.binding, { providerId: "codex", executionProfile: retained });
      const remote = installRemoteBackendFixture(root, [], {
        capabilities: ["agent_runtime.transition"],
        results: { "agent_runtime.transition": { schemaVersion: 1,
          receipt: { ...repair,
            transitionLineage: { operationId: "repair-1", predecessorOperationId: "move-1" } } } },
      });
      const run = spawnSync(process.execPath, [fileURLToPath(new URL("../cli/dure.mjs", import.meta.url)),
        ...preview.continuation.rollback], {
        encoding: "utf8", timeout: 15_000,
        env: { ...process.env, HOME: root, DURE_HOME: root,
          HMUX_DISCOVERY_ROOT: join(root, "discovery"), DURE_APP_CHANNEL: "stable",
          DURE_SESSION_REQUEST_LOG: remote.requestLog,
          DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
          DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
          PATH: `${remote.bin}:${process.env.PATH}` },
      });
      expect(run.status, run.stderr || run.stdout).toBe(0);
      expect(JSON.parse(run.stdout)).toMatchObject({ ok: true, result: { receipt: {
        executionProfile: { kind: "credential_reference", reference_id: "retained-account" },
      } } });
      const requests = readFileSync(remote.requestLog, "utf8").trim().split("\n").map(JSON.parse);
      const transition = requests.find((request) => request.operation === "agent_runtime.transition");
      expect(transition).toMatchObject({ requestId: "rollback-request-1", body: {
        schemaVersion: 1, agentId: "agent-1", targetInteractionProfile: profile, expectedSourceRevision: 7, expectedOperationId: "move-1",
      } });
      expect(transition.body).not.toHaveProperty("targetExecutionProfile");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
  it.each([undefined, { operationId: "repair-1", predecessorOperationId: "another-move" }])(
    "does not confirm a repair without its exact predecessor: %j", async (transitionLineage) => {
      const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1,
        receipt: { ...nativeRuntimeReceipt({ kind: "provider_default" }, 8, "repair-1"), transitionLineage } } }));
      const result = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"],
        expectedRevision: 7, expectedOperationId: "move-1", resolveBackend: async () => fixture().backend, requestBackend });
      expect(result).toMatchObject({ ok: false, error: { code: "runtime_response_invalid" } });
      expect(requestBackend).toHaveBeenCalledOnce();
    },
  );
  it.each([
    { args: ["get", "agent-1"], expectedRevision: 7, expectedOperationId: "move-1" },
    { args: ["switch", "agent-1", "terminal"], expectedOperationId: "move-1" },
    { args: ["switch", "agent-1", "terminal"], expectedRevision: 7, expectedOperationId: "" },
    { args: ["switch", "agent-1", "terminal"], expectedRevision: 7, expectedOperationId: "bad operation" },
  ])("refuses malformed repair identity before backend access: %j", async (options) => {
    const resolveBackend = vi.fn();
    expect(await collectAgentRuntimeCommand({ ...options, resolveBackend })).toMatchObject({
      ok: false, error: { code: "runtime_command_invalid" },
    });
    expect(resolveBackend).not.toHaveBeenCalled();
  });
  it.each([0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, Number.MAX_SAFE_INTEGER + 1])(
    "refuses an invalid repair revision %s before backend access", async (expectedRevision) => {
      const resolveBackend = vi.fn();
      const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"], expectedRevision, resolveBackend });
      expect(report).toMatchObject({ ok: false, error: { code: "runtime_command_invalid" } });
      expect(resolveBackend).not.toHaveBeenCalled();
    },
  );
  it("documents the supported move separately from source-folder recovery", () => {
    expect(RUNTIME_HELP).toContain("dure runs move");
    expect(RUNTIME_HELP).toContain("--expected-revision");
    expect(RUNTIME_HELP).not.toContain("Moving an\nexisting conversation to another project is not supported");
    expect(() => assertNoConversationProjectOptions({ projectSpecified: true })).toThrow("dure runs move AGENT --project PROJECT --json");
  });
  it("previews without effects and carries the exact source revision and owning backend into apply", async () => {
    const f = fixture();
    const preview = await collectAgentProjectMove(f);
    expect(preview).toMatchObject({ ok: true, state: "preview", execution: "not_requested" });
    expect(f.requestBackend).toHaveBeenCalledOnce();
    expect(f.requestBackend.mock.calls[0][1].requiredCapabilities).toEqual([
      "agent_runtime.project_move.preview.v1", "agent_runtime.project_move.apply.v1"]);
    const opts = parseRunsOptions(preview.continuation.apply.slice(1));
    const apply = await collectRunsCommand({ opts, resolveBackend: async () => f.backend, requestBackend: f.requestBackend });
    expect(apply).toMatchObject({ ok: true, projectMove: { state: "completed" } });
    expect(f.requestBackend.mock.calls[1][1]).toMatchObject({ operation: "agent_runtime.project_move.apply.v1",
      requestId: "request-1", body: { plan: f.plan, confirmRestart: true } });
    expect(formatAgentProjectMove(preview, { agentId: "agent-1", name: "worker", selector: "worker" })).toContain("From: old — /old");
  });
  it("moves to the project a name selects, by its whole ID (#2924)", async () => {
    const f = fixture(); const preview = await collectAgentProjectMove(f);
    const plan = preview.continuation.apply[preview.continuation.apply.indexOf("--move-plan") + 1];
    const listed = { schemaVersion: 1, complete: true, projects: [{ id: "new", displayName: "New project",
      rootId: `root_${"0".repeat(32)}`, repositoryId: `repo_${"0".repeat(32)}` }] };
    f.backend.profile.expected = { capabilities: ["projects.list"] };
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) =>
      (request.operation === "projects.list" ? { result: listed } : answer(profile, request)));
    const result = await collectRunsCommand({ opts: parseRunsOptions(["move", "agent-1", "--project", "New project",
      "--move-plan", plan, "--confirm-restart"]), resolveBackend: async () => f.backend, requestBackend: f.requestBackend });
    expect(result.projectMove).toMatchObject({ projectId: "new", projectSelector: "New project" });
    expect(f.requestBackend.mock.calls.slice(1).map(([, request]) => request.operation))
      .toEqual(["projects.list", "agent_runtime.project_move.apply.v1"]);
  });
  it("requires a reviewed plan before restart", async () => {
    const f = fixture();
    const result = await collectRunsCommand({ opts: parseRunsOptions(["move", "agent-1", "--project", "new", "--confirm-restart"]),
      resolveBackend: vi.fn(), requestBackend: f.requestBackend });
    expect(result.ok).toBe(false);
    expect(f.requestBackend).not.toHaveBeenCalled();
  });
  it("retains the same plan after response loss without repeating preview or launching again", async () => {
    const f = fixture(); const preview = await collectAgentProjectMove(f);
    f.requestBackend.mockRejectedValue(new Error("response lost"));
    const opts = parseRunsOptions(preview.continuation.apply.slice(1));
    const result = await collectAgentProjectMove({ ...f, movePlan: opts.movePlan, confirmRestart: opts.confirmRestart });
    expect(result).toMatchObject({ ok: false, execution: "unconfirmed" });
    expect(result.continuation.retry).toEqual(preview.continuation.retry);
    expect(f.requestBackend).toHaveBeenCalledTimes(2);
  });
  it.each([
    ["provider_credential_profile_unavailable", "folder is missing", true],
    // The account can be used; only the session's login is old, which no step fixes yet.
    ["provider_credential_profile_stale_generation", "registered again", false],
  ])("says why a move was refused for the agent's own login before anything stopped: %s (#2662)", async (code, words, retry) => {
    const f = fixture();
    f.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_remote_error", { details: { code } }));
    const result = await collectAgentProjectMove(f);
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "not_requested", error: { remoteCode: code } });
    expect(result.error.message).toContain(words);
    expect(result.error.message).toContain("Nothing was stopped or moved.");
    if (retry) expect(result.error.message).toContain("Once that account can be used again, run the same command again.");
    else expect(result.error.message).toMatch(/Nothing was stopped or moved\.$/);
    expect(formatAgentProjectMove(result, { agentId: "agent-1", name: "worker", selector: "worker" }))
      .toContain(`${code}: ${result.error.message}`);
  });
  it("says a preview the backend refused for a busy session moved nothing (#2662)", async () => {
    const f = fixture();
    f.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_remote_error",
      { details: { code: "agent_runtime_source_busy", reasonCode: "agent_working" } }));
    const result = await collectAgentProjectMove(f);
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "not_requested",
      error: { remoteCode: "agent_runtime_source_busy" } });
    expect(result.error.message).toContain("Nothing was stopped or moved. Wait for that work to finish");
    expect(result.error.message).not.toContain("switched");
  });
  /** The apply of a previewed plan, answered by `refusal`. A read of the
   * agent's runtime after it answers `observed`, or fails without one;
   * `read: false` asserts that none is made. */
  async function applyAnswered(refusal, observed, { read = true } = {}) {
    const f = fixture(); const preview = await collectAgentProjectMove(f);
    f.requestBackend.mockImplementation(async (_, request) => {
      if (request.operation === "agent_runtime.projection.inspect" && observed) return { result: observed };
      throw refusal;
    });
    const opts = parseRunsOptions(preview.continuation.apply.slice(1));
    const result = await collectAgentProjectMove({ ...f, movePlan: opts.movePlan, confirmRestart: opts.confirmRestart });
    const operations = f.requestBackend.mock.calls.slice(1).map(([, request]) => request.operation);
    // The plan is applied once, never again, and read once after when its
    // answer leaves the outcome open.
    expect(operations).toEqual(["agent_runtime.project_move.apply.v1", ...(read ? ["agent_runtime.projection.inspect"] : [])]);
    return { preview, result, operations,
      text: formatAgentProjectMove(result, { agentId: "agent-1", name: "worker", selector: "worker" }) };
  }
  /** The agent's runtime as `dure runtime get` reads it. */
  const projectionContext = agentRuntimeProjectionContext("agent-1", "codex");
  const stable = (selectionRevision, transitionLineage) => ({ schemaVersion: 1, state: "stable", projectionContext,
    receipt: { ...nativeRuntimeReceipt({ kind: "provider_default" }, selectionRevision), providerId: "codex",
      ...(transitionLineage ? { transitionLineage } : {}) } });
  /** The runtime after this plan's move committed, its Agent in `workspace`. */
  const committed = (workspace = { workspaceId: "new-workspace", projectId: "new", rootPath: "/new" }) => {
    const value = stable(8, { operationId: "move-1" });
    value.receipt.authority.authority.runtimeWorkspaceId = "new-workspace";
    return { ...value, projectionContext: { ...projectionContext, workspace,
      agent: { ...projectionContext.agent, workspaceId: workspace.workspaceId },
      project: { projectId: workspace.projectId, rootPath: workspace.rootPath } } };
  };
  const transitioning = (operationId, stage) => ({ schemaVersion: 1, state: "transitioning", agentId: "agent-1",
    projectionContext, operationId, stage, journalRevision: 1, targetInteractionProfile: "native_cli",
    targetExecutionProfile: { kind: "provider_default" } });
  const answered = (code, reasonCode) => new BackendTransportError("backend_transport_remote_error",
    { details: { code, ...(reasonCode ? { reasonCode } : {}) } });

  const MOVE_KEEPS_TRYING = "The move is under way, and Dure keeps trying on its own.";
  /** The exit code of `dure runs move` with `result`, as runs-command reports it. */
  const exitCode = (result) => runsCommandExitCode({ ok: result.ok, projectMove: result });
  /** The words a refusal on the contract's closed list starts with. */
  const CANNOT_MOVE = {
    agent_project_move_already_in_project: "The agent is already in that project, so nothing was stopped or moved.",
    agent_project_move_project_not_registered: "That project isn't registered on this backend, so nothing was stopped " +
      "or moved. Register its folder there with dure projects register new --path <absolute-path> --backend " +
      "remote-owner, then preview the move again.",
    agent_project_move_history_unavailable: "Dure can't find this conversation's saved history, so nothing was " +
      "stopped or moved. If it's new, move it once it has answered.",
    agent_project_move_structured_unsupported: "This kind of conversation can't move to another project yet, so " +
      "nothing was stopped or moved. Start a new agent there instead.",
    conversation_project_move_unsupported: "This kind of conversation can't move to another project yet, so " +
      "nothing was stopped or moved. Start a new agent there instead.",
    agent_project_move_provider_version_unsupported: "This agent's Claude Code can't move a Terminal conversation " +
      "yet, so nothing was stopped or moved. Switch it to Chat, then move it.",
    agent_project_move_provider_version_unavailable: "Dure couldn't check this agent's Claude Code, so nothing " +
      "was stopped or moved. Try again in a moment. If it still can't, switch the agent to Chat, then move it.",
    agent_project_move_background_session: "Claude Code still runs this conversation, or a copy of it, in the " +
      "background, so nothing was stopped or moved. In another terminal on the agent's computer, list its background " +
      "sessions with claude agents --json --all, stop the one in the agent's folder with claude stop <ID>, then preview the move again.",
    agent_project_move_source_unavailable: "The agent's session is changing, stopping, waiting to be resumed, or " +
      "being removed, so nothing was stopped or moved. See where it stands with dure runs show agent-1, then " +
      "preview the move again.",
  };
  it("words every cause on the contract's closed list (#2662)", () => {
    expect(Object.keys(CANNOT_MOVE).sort()).toEqual(agentProjectMoveRefusalCodes().sort());
  });
  it("names the background session to stop, only by what can stand in a command (#3893)", async () => {
    const refusal = async (backgroundSessionId, accountFolder, agentFolder) => {
      const f = fixture();
      f.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_project_move_background_session", backgroundSessionId, accountFolder, agentFolder } }));
      return (await collectAgentProjectMove(f)).error.message;
    };
    expect(await refusal("1a2b3c4d")).toContain("run claude stop 1a2b3c4d, then preview the move again.");
    for (const id of ["", "-x", "a; b", "a\nb", 7]) expect(await refusal(id)).toContain("with claude agents --json --all, stop");
    // Its folder tells it apart in that list.
    expect(await refusal(undefined, "/home/ada/a", "my project")).toContain("with CLAUDE_CONFIG_DIR=/home/ada/a claude agents " +
      '--json --all, stop the one in "my project" with CLAUDE_CONFIG_DIR=/home/ada/a claude stop <ID>, then');
    for (const folder of ["", "/a", "a\nb", 7])
      expect(await refusal(undefined, undefined, folder)).toContain("stop the one in the agent's folder with");
    // Only the agent's own account folder has the session.
    expect(await refusal("1a2b3c4d", "/home/ada/.dure/accounts/claude-ada"))
      .toContain("run CLAUDE_CONFIG_DIR=/home/ada/.dure/accounts/claude-ada claude stop 1a2b3c4d, then");
    expect(await refusal("1a2b3c4d", "/home/ada's $(x)"))
      .toContain("run CLAUDE_CONFIG_DIR='/home/ada'\\''s $(x)' claude stop 1a2b3c4d, then");
    for (const folder of ["", "relative", "/a\nb", 7])
      expect(await refusal("1a2b3c4d", folder)).toContain("run claude stop 1a2b3c4d, then");
  });
  it.each(Object.entries(CANNOT_MOVE))("says why the backend can't move it for %s, and that nothing moved (#2662)", async (code, words) => {
    const f = fixture();
    f.requestBackend.mockRejectedValue(answered(code));
    const refused = await collectAgentProjectMove(f);
    expect(refused).toMatchObject({ ok: false, state: "refused", error: { remoteCode: code } });
    expect(refused.error.message.startsWith(words)).toBe(true);
    // The cause, that nothing moved, then what to do.
    expect(refused.error.message).not.toContain("Nothing was stopped or moved.");
    // The same cause at an apply that changed nothing says the same, and
    // the next step is a new preview rather than this plan again.
    const { result, text } = await applyAnswered(answered(code), stable(7));
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "refused",
      continuation: { preview: ["runs", "move", "agent-1", "--project", "new", "--backend", "remote-owner", "--json"] } });
    expect(result.error.message).toBe(refused.error.message);
    expect(text).toContain("Preview again: ");
    expect(text).not.toContain("Apply again");
    // Only a version that can't move, or can't be checked, leads to Chat, before and after a plan,
    // by the whole Agent ID that command takes (#3893).
    const version = code.startsWith("agent_project_move_provider_version_");
    for (const report of [refused, result])
      expect(report.continuation?.switchToChat).toEqual(
        version ? ["runtime", "switch", "agent-1", "chat", "--backend", "remote-owner", "--json"] : undefined);
    if (version) expect(text).toContain("Switch to Chat: dure runtime switch agent-1 chat --backend remote-owner\nPreview again: ");
    else expect(text).not.toContain("Switch to Chat");
    // A command in the words names the agent as the person selected it.
    if (code === "agent_project_move_source_unavailable") expect(text).toContain("with dure runs show worker, then");
  });
  it("keeps the exact plan for a cause on the list when the read after it fails (#2662)", async () => {
    const { preview, result, text } = await applyAnswered(answered("agent_project_move_history_unavailable"), undefined);
    expect(result).toMatchObject({ ok: false, state: "unconfirmed", execution: "unconfirmed" });
    expect(result.continuation).toEqual(preview.continuation);
    expect(text).not.toContain("Nothing was stopped or moved.");
    expect(text).toContain("After response loss, inspect status and retain this exact plan; do not create another move.");
  });
  it("says a move admitted before a cause on the list is under way, which the backend drives on (#2662)", async () => {
    const { result } = await applyAnswered(answered("agent_project_move_history_unavailable"),
      transitioning("move-1", "admitted"));
    expect(result).toMatchObject({ ok: false, state: "waiting", execution: "admitted" });
    expect(result.error.message).toBe(MOVE_KEEPS_TRYING);
  });
  it("names only causes the backend sends outside its tests (#2662)", () => {
    const crates = fileURLToPath(new URL("../crates", import.meta.url));
    const sent = new Set(readdirSync(crates, { recursive: true })
      .filter((name) => name.endsWith(".rs") && !/test/.test(name))
      .flatMap((name) => readFileSync(join(crates, name), "utf8")
        .match(/"(agent_project_move|conversation_project_move)_[a-z_]+/g) ?? [])
      .map((quoted) => quoted.slice(1)));
    expect(agentProjectMoveRefusalCodes().filter((code) => !sent.has(code))).toEqual([]);
  });
  it("refuses an apply whose login was refused when the agent's runtime is as it was, with the same plan (#2662, #2877)", async () => {
    // A backend refuses that login before it admits a new move: the source
    // still reads the revision the plan was previewed at.
    const { preview, result, operations, text } = await applyAnswered(
      answered("provider_credential_profile_unavailable"), stable(7));
    expect(operations).toEqual(["agent_runtime.project_move.apply.v1", "agent_runtime.projection.inspect"]);
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "refused",
      error: { remoteCode: "provider_credential_profile_unavailable" } });
    expect(result.error.message).toContain("folder is missing");
    expect(result.error.message).toContain("Nothing was stopped or moved. Once that account can be used again, run the same command again.");
    expect(result.continuation).toEqual(preview.continuation);
    expect(text).toContain(`project move refused`);
    expect(text).toContain(`Apply again: ${dureCommandLine(preview.continuation.apply)}`);
    expect(text).not.toContain("After response loss");
  });
  it("names the check of the account's folder that the agent's own login failed, and what fixes it (#2662)", async () => {
    // The backend names the check beside the registry's code.
    const refused = new BackendTransportError("backend_transport_remote_error", { details: {
      code: "provider_credential_profile_unavailable", reasonCheck: "provider_account_login_untrusted" } });
    const { result } = await applyAnswered(refused, stable(7));
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "refused" });
    expect(result.error.message).toBe("The session's account can't be used on this backend: its sign-in is not a " +
      "private file of this user, a link for example, so remove the account and add it again. Nothing was stopped " +
      "or moved. Once that account can be used again, run the same command again.");
    expect(result.error.message).not.toContain("folder is missing");
  });
  it("says a move whose login was refused is under way when its runtime shows it admitted (#2662, #2877)", async () => {
    // An older backend, or a retry of a move it already admitted, refuses
    // that login after admission, and recovery finishes the move once the
    // login can be used.
    const { result, text } = await applyAnswered(answered("provider_credential_profile_unavailable"),
      transitioning("move-1", "admitted"));
    expect(result).toMatchObject({ ok: false, state: "waiting", execution: "admitted" });
    expect(exitCode(result)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
    expect(result.error.message).toContain("folder is missing");
    expect(result.error.message).toContain("The move is under way: Dure finishes it on its own once that is resolved.");
    expect(result.error.message).not.toContain("run the same command again");
    expect(text).toContain("Status: dure runs show worker");
    expect(text).not.toContain("--move-plan");
  });
  it("says what an admitted move waits on when the backend names its login's check (#2662)", async () => {
    // A retry of a move the backend already admitted names the check its
    // login failed as the one the move waits on, beside the registry's code.
    const waiting = (pendingCheck) => new BackendTransportError("backend_transport_remote_error", { details: {
      code: "provider_credential_profile_unavailable", pendingCheck } });
    const { result } = await applyAnswered(waiting("credential_overlay_wrong_type"), transitioning("move-1", "admitted"));
    expect(result).toMatchObject({ ok: false, state: "waiting", execution: "admitted",
      error: { pendingCheck: "credential_overlay_wrong_type" } });
    expect(result.error.message).toBe("The move to /new is under way. It finishes once the account folder's own " +
      "files, folders or links where Dure shares the provider's are moved out of it.");
    // The backend names the check only for a move it admitted, so a read
    // that failed takes its word; a read that shows another change doesn't.
    const unread = await applyAnswered(waiting("credential_overlay_wrong_type"), undefined);
    expect(unread.result).toMatchObject({ ok: false, state: "waiting", execution: "admitted" });
    expect(unread.result.error.message).toBe(result.error.message);
    expect(unread.text).not.toContain("run the same command again");
    const other = await applyAnswered(waiting("credential_overlay_wrong_type"), transitioning("move-2", "admitted"));
    expect(other.result).toMatchObject({ ok: false, state: "unconfirmed", execution: "unconfirmed" });
    // A check this client doesn't word reads as before.
    for (const pendingCheck of ["provider_account_login_v9", "toString"]) {
      const unknown = await applyAnswered(waiting(pendingCheck), transitioning("move-1", "admitted"));
      expect(unknown.result.error.message, pendingCheck)
        .toContain("The move is under way: Dure finishes it on its own once that is resolved.");
    }
  });
  it.each([
    ["parked for repair", transitioning("move-1", "repair_required"), "repair_required",
      "Resume in the source folder: dure runs resume worker --confirm-restart"],
    ["done meanwhile", committed(), "completed", "project move completed"],
  ])("reads a move %s after a refusal whose outcome its answer leaves open (#2662, #2877)", async (_, observed, state, line) => {
    const { result, text } = await applyAnswered(answered("provider_credential_profile_unavailable"), observed);
    expect(result.state).toBe(state);
    expect(text).toContain(line);
    if (state === "completed") expect(result.result).toEqual({ schemaVersion: 1, receipt: observed.receipt, workspace: observed.projectionContext.workspace });
  });
  it("refuses an apply whose login was registered again when the runtime is as it was, and offers no plan that stays old (#2662)", async () => {
    const { result, text } = await applyAnswered(answered("provider_credential_profile_stale_generation"), stable(7));
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "refused" });
    expect(result.error.message).toContain("registered again");
    expect(result.error.message).toMatch(/Nothing was stopped or moved\.$/);
    expect(text).not.toContain("Apply again");
    expect(text).not.toContain("--move-plan");
  });
  it("leaves a move unconfirmed that is under way with a login registered again, which promises no end (#2662)", async () => {
    const code = "provider_credential_profile_stale_generation";
    const { preview, result, text } = await applyAnswered(answered(code), transitioning("move-1", "admitted"));
    expect(result).toMatchObject({ ok: false, state: "unconfirmed", execution: "unconfirmed", error: { remoteCode: code } });
    expect(exitCode(result)).toBe(2);
    expect(result.continuation).toEqual(preview.continuation);
    expect(text).not.toContain("under way");
    expect(text).toContain("After response loss, inspect status and retain this exact plan; do not create another move.");
  });
  it("says a move the backend still drives for no login of its own is under way, as the app does (#2662)", async () => {
    const code = "agent_runtime_transition_store_failed";
    const { result, text } = await applyAnswered(answered(code), transitioning("move-1", "admitted"));
    expect(result).toMatchObject({ ok: false, state: "waiting", execution: "admitted", error: { remoteCode: code } });
    expect(result.error.message).toBe(MOVE_KEEPS_TRYING);
    // Waiting exits as it does for the switch and the restart.
    expect(exitCode(result)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
    // A stop of the old session that failed names how to find its provider.
    const stop = await applyAnswered(answered("agent_runtime_stop_failed"), transitioning("move-1", "admitted"));
    expect(stop.result.error.message).toBe(`${MOVE_KEEPS_TRYING} If it stays that way, the old session's provider may ` +
      "still run: dure ls shows its PID, and the move goes on once that process has ended.");
    expect(text).toContain("Status: dure runs show worker");
    expect(text).toContain("Running the move again is not needed.");
    expect(text).not.toContain("--move-plan");
  });
  it("says a move waits for the old session's stop that Hmux couldn't confirm, without reading again (#2662)", async () => {
    const { result } = await applyAnswered(answered("agent_runtime_stop_outcome_unknown"), stable(7), { read: false });
    expect(exitCode(result)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
    expect(result).toMatchObject({ ok: false, state: "waiting", execution: "admitted" });
    expect(result.error.message).toBe("Hmux could not confirm that the old session stopped, so the move waits for it. " +
      "Dure keeps trying on its own and finishes the move once that session has stopped.");
  });
  it.each([
    ["the read fails", undefined],
    ["another change is under way", transitioning("move-2", "admitted")],
    ["another change came since", stable(8, { operationId: "switch-1" })],
    ["its move committed outside the destination", committed({ workspaceId: "workspace-1", projectId: "old", rootPath: "/old" })],
  ])("leaves an apply refused for the agent's own login unconfirmed when %s, with its exact plan (#2662)", async (_, observed) => {
    const { preview, result, text } = await applyAnswered(answered("provider_credential_profile_unavailable"), observed);
    expect(result).toMatchObject({ ok: false, state: "unconfirmed", execution: "unconfirmed",
      error: { remoteCode: "provider_credential_profile_unavailable" } });
    expect(result.error.message).toContain("folder is missing");
    expect(result.error.message).toContain("Nothing was stopped. Once that account can be used again, run the same command again.");
    expect(result.error.message).not.toContain("moved");
    expect(result.error.message).not.toContain("Nothing was stopped or changed.");
    expect(result.continuation.retry).toEqual(preview.continuation.retry);
    expect(result.continuation).toEqual(preview.continuation);
    expect(text).toContain(`provider_credential_profile_unavailable: ${result.error.message}`);
    expect(text).toContain("After response loss, inspect status and retain this exact plan; do not create another move.");
  });
  it.each([
    ["a turn started after the preview", "agent_runtime_source_busy", "agent_working", "Nothing was stopped or moved. Wait for that work to finish, or finish, answer or stop it inside the session, then preview the move again."],
    ["its stop found the source busy", "agent_runtime_source_retained", "agent_working", "then preview the move again."],
    ["its stop kept the source", "agent_runtime_source_retained", undefined, "as a new request: repeating this one only repeats this answer."],
    ["the source changed since the preview", "agent_project_move_preview_stale", undefined, "changed since this move was previewed, so the plan no longer matches them. Nothing was stopped or moved. Preview the move again."],
  ])("refuses an apply when %s and offers only a new preview (#2662)", async (_, code, reasonCode, words) => {
    const { result, text } = await applyAnswered(answered(code, reasonCode), undefined, { read: false });
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "refused", error: { remoteCode: code } });
    expect(result.error.message).toContain(words);
    // A move's words, not a switch's (#2662).
    expect(result.error.message).not.toContain("switched");
    // That answer ended the plan: no exact apply is offered again.
    expect(result.continuation).toEqual({ preview: ["runs", "move", "agent-1", "--project", "new", "--backend", "remote-owner", "--json"] });
    // Text selects the Agent again as the person did, on the backend they
    // chose; --json keeps the exact preview.
    expect(text).toContain("Preview again: dure runs move worker --project new");
    expect(text).not.toMatch(/Preview again: .*--(?:json|backend)/u);
    expect(formatAgentProjectMove(result, { agentId: "agent-1", name: "worker", selector: "worker", backendId: "remote-owner" }))
      .toContain("Preview again: dure runs move worker --project new --backend remote-owner");
    expect(text).not.toContain("--move-plan");
    expect(text).not.toContain("After response loss");
  });
  it("keeps an apply the backend failed for another reason unconfirmed when its runtime can't be read, with its exact plan (#2662)", async () => {
    const { preview, result, text } = await applyAnswered(answered("agent_runtime_transition_store_failed"));
    expect(result).toMatchObject({ ok: false, state: "unconfirmed", execution: "unconfirmed" });
    expect(result.continuation).toEqual(preview.continuation);
    expect(text).toContain("After response loss, inspect status and retain this exact plan; do not create another move.");
  });
  it("refuses an apply the backend failed for another reason when the runtime is as it was, with the same plan (#2662, #2877)", async () => {
    const { preview, result, text } = await applyAnswered(answered("agent_runtime_transition_store_failed"), stable(7));
    expect(result).toMatchObject({ ok: false, state: "refused", execution: "refused",
      error: { remoteCode: "agent_runtime_transition_store_failed" } });
    expect(result.error.message).toMatch(/ Nothing was stopped or moved\.$/);
    expect(text).toContain(`Apply again: ${dureCommandLine(preview.continuation.apply)}`);
    expect(text).not.toContain("After response loss");
  });
  it("rejects switching the backend of an existing preview before effects", async () => {
    const f = fixture(); const preview = await collectAgentProjectMove(f);
    const opts = parseRunsOptions(preview.continuation.apply.slice(1));
    const result = await collectAgentProjectMove({ ...f, movePlan: opts.movePlan, confirmRestart: opts.confirmRestart, backend: { profile: { id: "other-host" } } });
    expect(result.ok).toBe(false); expect(f.requestBackend).toHaveBeenCalledOnce();
  });
  it("rejects a target response that did not preserve conversation identity", async () => {
    const f = fixture(); const preview = await collectAgentProjectMove(f);
    f.requestBackend.mockResolvedValue({ result: { schemaVersion: 1, receipt: { agentId: "agent-1", providerConversationRef: "fresh" } } });
    const opts = parseRunsOptions(preview.continuation.apply.slice(1));
    const result = await collectAgentProjectMove({ ...f, movePlan: opts.movePlan, confirmRestart: opts.confirmRestart });
    expect(result).toMatchObject({ ok: false, execution: "unconfirmed" });
  });
  it("keeps unsupported destination flags rejected on ordinary resume", () => {
    expect(() => parseRunsOptions(["resume", "agent-1", "--project", "new"])).toThrow();
  });
});
