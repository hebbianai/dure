import { describe, expect, it, vi } from "vitest";
import { request, succeededStructuredReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { CHOOSE_PLACE, hereKey } from "../cli/lib/contracts/start-place.mjs";
import { CHILD_RESULT_POLICY_CAPABILITY } from "../cli/lib/run-child-results.mjs";
import { startWhereTaken } from "../cli/lib/run-cloud-refused.mjs";
import { chooseRunPlace, placeLine } from "../cli/lib/run-place.mjs";

const work = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" };
const home = { ...work, reference_id: "home" };
const cloud = { kind: "cloud", environmentId: "org~asenvcfg_qa", executionProfile: home };
const refused = (code = "cloud_usage_limit") => ({ ...cloud, refused: { code, executionProfile: home, agentId: "agent-cloud", operationId: "run-cloud" } });
const backend = { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: [CHOOSE_PLACE, CHILD_RESULT_POLICY_CAPABILITY] } } };
const ok = { report: { action: "apply", receipt: { state: "succeeded" } } };
const failed = (error_code, stage = "structured_prompt_delivery") => ({ report: { action: "apply",
  receipt: { state: "retry_required", recovery: { kind: "retry_required", stage, error_code } } } });

/** A run whose place question is answered with `answers`, one after another. */
async function run(answers, { results = [], flags = [], status, removed = { ok: true }, key = "key-1", parent } = {}) {
  const opts = parseOpts(["--project", "dure", "--cloud-if-possible", ...flags, "Do it"], { run: true });
  const steps = [];
  const requestBackend = vi.fn(async (_profile, { operation, body }) => {
    if (operation === "agent_spawn.child_result_policy.put") {
      steps.push(`tell ${body.notify} of ${body.operationId}`);
      return { result: { schemaVersion: 1, operationId: body.operationId, agentId: "agent-cloud", notify: body.notify, updatedAtMs: 1 } };
    }
    if (operation === "agent_spawn.status") {
      steps.push("status " + body.idempotencyKey);
      return { result: { schemaVersion: 1, receipt: status ?? null },
        backend: { id: "test", generation: "generation-1", protocol: { major: 1, minor: 0 }, capabilities: [], observedAtMs: 1 } };
    }
    if (operation !== "agent_spawn.choose_place") return { result: { schemaVersion: 1, projects: [] } };
    steps.push("ask");
    const destination = answers.length > 1 ? answers.shift() : answers[0];
    if (!destination) throw new Error("timeout");
    return { result: { schemaVersion: 1, destination } };
  });
  const placeChoice = await chooseRunPlace(opts, { backend, requestBackend, providerId: "codex", executionProfile: work,
    idempotencyKey: key, opts, app: { presenting: false } });
  const starts = [];
  const start = vi.fn(async (options) => {
    steps.push("start");
    starts.push(options);
    return results.shift();
  });
  const remove = vi.fn(async ({ agentId }) => {
    steps.push(`remove ${agentId}`);
    return removed;
  });
  const warn = vi.fn();
  const result = await startWhereTaken({ backend, requestBackend, placeChoice, executionProfile: placeChoice.executionProfile,
    idempotencyKey: key, worktree: { kind: "cloud" }, runtime: "chat", agentName: "fix", prompt: "Do it", parent, warn }, start, remove);
  return { result, starts, steps, warned: warn.mock.calls.flat().join("") };
}

const line = ({ placeChoice }) => placeLine(placeChoice, { receipt: { plan: { request: { executionProfile: work } } } });

describe("a cloud start that Dure chose and the cloud refused", () => {
  it("quotes the last line and goes on here even when another login has room", async () => {
    const answer = refused("cloud_start_refused");
    Object.assign(answer.refused, { detail: "No workers", alternative: "spare" });
    const { starts, steps } = await run([cloud, answer], { results: [failed("cloud_start_refused"), ok] });
    expect(steps).toEqual(["ask", "start", "ask", "remove agent-cloud", "ask", "start"]);
    expect(starts[1].worktree).toBeUndefined();
    expect(line(starts[1])).toBe("Dure chose this computer: Codex Cloud didn't start this task. Codex said: “No workers”");
  });

  it("goes on here as one new agent, after the refused one ended", async () => {
    const { result, starts, steps } = await run([cloud, refused()], { results: [failed("cloud_usage_limit"), ok] });
    expect(result).toBe(ok);
    expect(steps).toEqual(["ask", "start", "ask", "remove agent-cloud", "ask", "start"]);
    expect(starts[1]).toMatchObject({ idempotencyKey: "key-1-here", worktree: undefined, runtime: undefined,
      executionProfile: work, appSelected: true, agentName: "fix", prompt: "Do it" });
    expect(line(starts[1])).toBe("Dure chose this computer: Codex Cloud refused the task, because account “home” reached its limit.");
  });

  it("doesn't ask the cloud again when the command is repeated, and finds the same agent", async () => {
    const { starts, steps } = await run([refused()], { results: [ok] });
    expect(steps).toEqual(["ask", "ask", "remove agent-cloud", "ask", "start"]);
    expect(starts[0].idempotencyKey).toBe("key-1-here");
    expect(starts[0].worktree).toBeUndefined();
  });

  it.each([
    [["--worktree", "fix"], { kind: "dedicated", branch: "agent/fix" }],
    [["--no-worktree"], { kind: "project_root" }],
  ])("keeps the explicit local checkout after refusal with %j", async (flags, worktree) => {
    const { starts } = await run([cloud, refused()], { flags, results: [failed("cloud_usage_limit"), ok] });
    expect(starts[1].worktree).toEqual(worktree);
  });

  it("starts nothing here when somebody sent the task there again meanwhile", async () => {
    const first = failed("cloud_usage_limit");
    const { result, starts, warned } = await run([cloud, refused(), cloud], { results: [first] });
    expect(result).toBe(first);
    expect(starts).toHaveLength(1);
    expect(warned).toContain("was sent to Codex Cloud again meanwhile, so nothing was started here.");
  });

  it("tells a lead nothing of the refused agent, which never had the task", async () => {
    const { steps } = await run([cloud, refused()], { results: [failed("cloud_usage_limit"), ok], parent: { agentId: "lead" } });
    expect(steps).toEqual(["ask", "start", "ask", "tell none of run-cloud", "remove agent-cloud", "ask", "start"]);
  });

  it("starts nothing here while the refused agent can't be ended", async () => {
    const first = failed("cloud_usage_limit");
    const removed = { ok: false, error: { code: "backend_unavailable", message: "The backend is away." } };
    const { result, starts, warned } = await run([cloud, refused()], { results: [first], removed });
    expect(result).toBe(first);
    expect(starts).toHaveLength(1);
    expect(warned).toContain("so nothing was started here: The backend is away. Run the same command with --idempotency-key key-1 to go on.");

    // The refused start isn't sent again: that would overwrite why it was refused.
    const repeated = await run([refused()], { removed });
    expect(repeated.starts).toEqual([]);
    expect(repeated.result.report).toMatchObject({ kind: "dure.agent_spawn.error", error: { code: "backend_unavailable" } });
  });

  it.each(["agent_conversation_turn_unconfirmed", "cloud_turn_failed"])("says that nobody knows after %s, and starts nothing", async (code) => {
    const { starts, steps, warned } = await run([cloud], { results: [failed(code)] });
    expect(starts).toHaveLength(1);
    expect(steps).not.toContain("remove agent-cloud");
    expect(warned).toBe("Codex Cloud gave no answer, so Dure doesn't know whether it has the task. Check there before you start it again.\n");
  });

  it("says so too when the answer to the start was lost, and not when nothing was sent", async () => {
    const lost = await run([cloud], { results: [{ report: { action: "apply", kind: "dure.agent_spawn.error" } }] });
    expect(lost.warned).toContain("Codex Cloud gave no answer");
    const limit = await run([cloud], { results: [failed("cloud_usage_limit")] });
    expect(limit.warned).toBe("Dure doesn't know whether Codex Cloud has the task. Check there before you start it again.\n");
    const unsent = await run([cloud], { results: [failed("agent_spawn_worktree_failed", "worktree")] });
    expect(unsent.warned).toBe("");
  });

  it("checks another login and its own environment only after proving the task never arrived", async () => {
    const limit = refused("cloud_task_limit");
    const otherLogin = { ...work, credential_generation: "work-3" };
    const other = { kind: "cloud", executionProfile: otherLogin, environmentId: "asenvcfg_work" };
    const { starts, steps } = await run([cloud, limit, limit, other], { results: [failed("cloud_task_limit"), ok] });
    expect(steps).toEqual(["ask", "start", "ask", "remove agent-cloud", "ask", "ask", "start"]);
    expect(starts[1]).toMatchObject({ idempotencyKey: "key-1-here", executionProfile: otherLogin, appSelected: false,
      worktree: { kind: "cloud", environmentId: "asenvcfg_work" } });
    // Two references can share a login generation.
    const alias = await run([cloud, limit, limit, { ...other, executionProfile: work }], { results: [failed("cloud_task_limit"), ok] });
    expect(alias.starts[1].worktree).toBeUndefined();
    expect(line(alias.starts[1])).toContain("Codex Cloud can't take more tasks on this login right now.");
    const unknown = await run([cloud], { results: [failed("cloud_task_limit")] });
    expect(unknown.steps).toEqual(["ask", "start", "ask"]);
    expect(unknown.warned).toContain("doesn't know whether Codex Cloud has the task");
    const moved = await run([cloud, { kind: "here", why: { reason: "room" } }], { results: [failed("cloud_task_limit")] });
    expect(moved.starts).toHaveLength(1);
    const mismatch = { ...limit, refused: { ...limit.refused, operationId: "another" } };
    const replaced = await run([cloud, limit, mismatch], { results: [failed("cloud_task_limit")] });
    expect(replaced.starts).toHaveLength(1);
    const changed = await run([cloud, limit, cloud], { results: [failed("cloud_task_limit")] });
    expect(changed.starts).toHaveLength(1);
  });

  describe("a second cloud login", () => {
    const limit = refused("cloud_task_limit");
    const login = { ...work, credential_generation: "work-3" };
    const other = { kind: "cloud", executionProfile: login, environmentId: "asenvcfg_work" };
    const rejected = { ...other, refused: { code: "cloud_task_limit", executionProfile: login,
      agentId: "agent-work", operationId: "run-work", alternative: "spare" } };

    it("keeps a refusal on the second key when the original command is repeated", async () => {
      const { starts, result } = await run([limit, limit, limit, rejected], { results: [ok] });
      expect(starts).toEqual([]);
      expect(result.report.error).toMatchObject({ code: "cloud_task_limit" });
      expect(result.report.error.message).toContain("spare");
    });

    it("checks the second key for proof and warns if delivery is unconfirmed", async () => {
      const last = failed("cloud_task_limit");
      const { starts, result, warned, steps } = await run([cloud, limit, limit, other, other],
        { results: [failed("cloud_task_limit"), last] });
      expect(result).toBe(last);
      expect(starts).toHaveLength(2);
      expect(warned).toContain("doesn't know whether Codex Cloud has the task");
      expect(steps.at(-1)).toBe("ask");
    });

    it("does not warn of an unknown outcome after a proven second refusal", async () => {
      const { warned, starts } = await run([cloud, limit, limit, other, rejected],
        { results: [failed("cloud_task_limit"), failed("cloud_task_limit")] });
      expect(starts).toHaveLength(2);
      expect(warned).toBe("");
    });

    it("allows a fresh second key when replay finds no prior receipt", async () => {
      const { starts, steps } = await run([limit, limit, limit, other], { results: [ok] });
      expect(steps).toContain("status key-1-here");
      expect(starts.map(({ idempotencyKey }) => idempotencyKey)).toEqual(["key-1-here"]);
    });

    it("starts nothing if both the place and status of the second key are unavailable", async () => {
      const { starts, result } = await run([limit, limit, limit, undefined], { status: {}, results: [ok] });
      expect(starts).toEqual([]);
      expect(result.report.error.code).toBe("agent_run_start_pending");
    });

    it.each([
      ["agent_conversation_turn_unconfirmed", "it"],
      ["cloud_task_limit", "Codex Cloud"],
    ])("does not resubmit a second start with unconfirmed %s on replay", async (code, subject) => {
      const status = succeededStructuredReceipt(request({ idempotencyKey: "key-1-here", executionProfile: login,
        worktree: { kind: "cloud", environmentId: other.environmentId } }));
      const { inputs, stage } = status.completed.pop();
      status.state = "retry_required";
      status.recovery = { kind: "retry_required", stage, inputs, failed_attempt: 1, error_code: code };
      const { starts, result, steps } = await run([limit, limit, limit, other], { status, results: [ok] });
      expect(starts).toEqual([]);
      expect(steps).toContain("status key-1-here");
      expect(result.report.error.message).toContain("doesn't know whether " + subject + " has the task");
    });
  });

  it("never switches a named login or starts locally on its task limit", async () => {
    const first = failed("cloud_task_limit");
    first.report.receipt.recovery.error_detail = "Codex Cloud can't take more tasks on this login right now. Logins with room include work.";
    const { result, steps } = await run([cloud, refused("cloud_task_limit")], { results: [first], flags: ["--account", "home"] });
    expect(result).toBe(first);
    expect(steps).toEqual(["ask", "start", "ask"]);
  });

  it("still names the alternative on a repeated fixed start without applying it again", async () => {
    const limit = refused("cloud_task_limit");
    limit.refused.alternative = "spare";
    const { starts, result } = await run([limit], { flags: ["--account", "home"] });
    expect(starts).toHaveLength(0);
    expect(result.report.error.message).toContain("Login “spare” has room.");
  });

  it("names the step for a refusal that has one", async () => {
    const { starts } = await run([cloud, refused("cloud_cli_old")], { results: [failed("cloud_cli_old"), ok] });
    expect(line(starts[1])).toBe("Dure chose this computer: Codex CLI on the backend's computer is too old for Codex Cloud. Update it to 0.179.0 or later.");
  });

  it("starts nothing here when the backend can't be asked", async () => {
    const first = failed("cloud_sign_in");
    const { result, starts, warned } = await run([cloud, undefined], { results: [first] });
    expect(result).toBe(first);
    expect(starts).toHaveLength(1);
    expect(warned).toBe("");
  });

  it("keeps the key when nothing was planned yet", async () => {
    const { starts } = await run([cloud, { kind: "here", why: { reason: "setup", code: "cloud_cli_old" } }],
      { results: [{ report: { kind: "dure.agent_spawn.error" } }, ok] });
    expect(starts[1]).toMatchObject({ idempotencyKey: "key-1", worktree: undefined });
    expect(line(starts[1])).toContain("Codex CLI on the backend's computer is too old");
  });

  it("keeps a named account and the asked interface", async () => {
    const { starts } = await run([cloud, refused("cloud_sign_in")],
      { results: [failed("cloud_sign_in"), ok], flags: ["--account", "work", "--runtime", "chat"] });
    expect(starts[1]).toMatchObject({ appSelected: false, runtime: "chat" });
    expect(line(starts[1])).toContain("Codex Cloud isn't set up for this project yet.\nCodex Cloud couldn't start this task: Codex needs a ChatGPT sign-in");
  });

  it("makes one key from a key, and a UUID from a UUID", () => {
    expect(hereKey("key-1")).toBe("key-1-here");
    expect(hereKey("press-1")).toBe("press-1-here");
    expect(hereKey("1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed")).toBe("9b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed");
    expect(hereKey("f47ac10b-58cc-4372-a567-0e02b2c3d479")).toBe("747ac10b-58cc-4372-a567-0e02b2c3d479");
  });

  it("leaves a key that has no room for a second one alone", async () => {
    const { starts, steps, warned } = await run([cloud, refused()], { results: [failed("cloud_usage_limit")], key: "k".repeat(156) });
    expect(starts).toHaveLength(1);
    expect(warned).toContain("Run it again with a shorter --idempotency-key.");
    expect(steps).not.toContain("remove agent-cloud");
  });

  it("leaves a start that worked as it is", async () => {
    const { result, steps } = await run([cloud], { results: [ok] });
    expect(result).toBe(ok);
    expect(steps).toEqual(["ask", "start"]);
  });
});
