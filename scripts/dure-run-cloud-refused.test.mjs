import { describe, expect, it, vi } from "vitest";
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
async function run(answers, { results = [], flags = [], removed = { ok: true }, key = "key-1", parent } = {}) {
  const opts = parseOpts(["--project", "dure", "--cloud-if-possible", ...flags, "Do it"], { run: true });
  const steps = [];
  const requestBackend = vi.fn(async (_profile, { operation, body }) => {
    if (operation === "agent_spawn.child_result_policy.put") {
      steps.push(`tell ${body.notify} of ${body.operationId}`);
      return { result: { schemaVersion: 1, operationId: body.operationId, agentId: "agent-cloud", notify: body.notify, updatedAtMs: 1 } };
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
  it("goes on here as one new agent, after the refused one ended", async () => {
    const { result, starts, steps } = await run([cloud, refused()], { results: [failed("cloud_usage_limit"), ok] });
    expect(result).toBe(ok);
    expect(steps).toEqual(["ask", "start", "ask", "remove agent-cloud", "ask", "start"]);
    expect(starts[1]).toMatchObject({ idempotencyKey: "key-1-here", worktree: { kind: "project_root" }, runtime: undefined,
      executionProfile: work, appSelected: true, agentName: "fix", prompt: "Do it" });
    expect(line(starts[1])).toBe("Dure chose this computer: Codex Cloud refused the task, because account “home” reached its limit.");
  });

  it("doesn't ask the cloud again when the command is repeated, and finds the same agent", async () => {
    const { starts, steps } = await run([refused()], { results: [ok] });
    expect(steps).toEqual(["ask", "ask", "remove agent-cloud", "ask", "start"]);
    expect(starts[0].idempotencyKey).toBe("key-1-here");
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
    expect(starts[1]).toMatchObject({ idempotencyKey: "key-1", worktree: { kind: "project_root" } });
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
