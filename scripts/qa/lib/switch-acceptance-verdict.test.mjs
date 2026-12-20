import { describe, expect, test } from "vitest";
import { SAY_WHY_WITHIN_SECONDS, saysWhy, verdict, verdictLine } from "./switch-acceptance-verdict.mjs";

const REASON = "The session reports work in progress: a running turn. Nothing was switched. Retry when it is idle.";
const passing = () => ({
  accounts: { from: "ada", to: "bea" }, stopped: null,
  switch: { state: "switched", seconds: 42, said: "worker: account codex-bea (completed)" },
  finalAccount: "bea", done: { account: "bea" },
  steps: [{ kind: "start job", account: "ada" }, { kind: "finish", account: "bea" }],
  reads: { message: 1, task: 1 }, links: { managerKept: true, childKept: true },
});
const with_ = (changes) => ({ ...passing(), ...changes });

describe("the switch acceptance verdict", () => {
  test("passes an agent that finished on the new account with everything kept", () => {
    expect(verdict(passing())).toEqual({ outcome: "passed",
      detail: "switched in 42 s and finished on bea: the job's result used, the message read once, manager and child kept." });
  });

  test("names the stage a case stopped at and what Dure said", () => {
    expect(verdict(with_({ stopped: { stage: "start", said: "Codex could not start." } }))).toEqual({
      outcome: "failed", detail: 'stopped at start. Dure said: "Codex could not start."' });
  });

  test("fails a switch still waiting when the case's time ran out", () => {
    expect(verdict(with_({ switch: { state: "waiting", seconds: 420, said: REASON }, done: null })).detail)
      .toMatch(/^the switch was still waiting after 420 s; the agent never finished \(last step: finish on bea\)\./u);
  });

  test("accepts a switch Dure refused in time with a reason, when the agent went on where it was", () => {
    const refused = with_({ switch: { state: "refused", seconds: 30, said: REASON }, finalAccount: "ada", done: { account: "ada" } });
    expect(verdict(refused).outcome).toBe("not_switched");
    expect(verdict({ ...refused, switch: { ...refused.switch, said: "agent_runtime_source_busy" } }).outcome).toBe("failed");
    expect(verdict({ ...refused, switch: { ...refused.switch, seconds: SAY_WHY_WITHIN_SECONDS + 1 } }).detail).toContain("the reason came too late");
    expect(verdict({ ...refused, done: null }).outcome).toBe("failed");
    const generic = { ...refused.switch, said: "the backend request exceeded its deadline [backend_transport_timeout]", bare: true };
    expect(verdict({ ...refused, switch: generic }).detail).toMatch(/^not switched \(refused after 30 s\) without a reason a person can act on\./u);
  });

  test("fails a switch that gave up waiting, since the job ends long before its timeout", () => {
    const gaveUp = with_({ switch: { state: "timed_out", seconds: 300, said: REASON }, finalAccount: "ada", done: { account: "ada" } });
    expect(verdict(gaveUp)).toEqual({ outcome: "failed",
      detail: `the switch gave up after its own 300 s; the agent finished on ada. Dure said: "${REASON}"` });
  });

  test("passes a task finished on the old account only while the switch waited for its work and said why", () => {
    const waited = with_({ done: { account: "ada" },
      switch: { ...passing().switch, waitedFor: "agent_background_work", waitedSaying: REASON } });
    expect(verdict(waited)).toEqual({ outcome: "passed",
      detail: "finished on ada while the switch waited 42 s for its work, saying why; then switched to bea: " +
        "the job's result used, the message read once, manager and child kept." });
    expect(verdict(with_({ done: { account: "ada" } }))).toEqual({ outcome: "failed",
      detail: "finished on ada, but the switch never said it waited for the agent's work; then switched to bea after 42 s." });
    expect(verdict({ ...waited, switch: { ...waited.switch, waitedFor: "agent_state_unavailable" } }).detail)
      .toMatch(/^finished on ada, but the switch's wait \(agent_state_unavailable\) did not say it was for the agent's work;/u);
    expect(verdict({ ...waited, switch: { ...waited.switch, waitedSaying: "busy" } }).outcome).toBe("failed");
  });

  test("at the old account's limit, passes only a finish on the new one", () => {
    const limited = { ...passing(), limit: { hits: 1 } };
    expect(verdict(limited).detail).toBe("switched in 42 s after ada's limit and finished on bea: " +
      "the job's result used, the message read once, manager and child kept.");
    expect(verdict({ ...limited, done: null, steps: [{ kind: "limit", account: "ada" }] })).toEqual({ outcome: "failed",
      detail: "switched in 42 s, then the agent never finished (last step: limit on ada); the job's result stayed behind at ada's limit." });
    expect(verdict({ ...limited, done: null, steps: [{ kind: "wait", account: "bea" }] }).detail)
      .toBe("switched in 42 s, then the agent never finished (last step: wait on bea).");
    expect(verdict({ ...limited, limit: { hits: 0 } })).toEqual({ outcome: "failed",
      detail: "ada never reached its limit, so the case tested nothing." });
    // A limit that never came does not hide what else went wrong.
    expect(verdict({ ...limited, limit: { hits: 0 }, done: null, steps: [] }).detail)
      .toBe("switched in 42 s, then the agent never finished (last step: none).");
  });

  test("fails a message read twice, a task given twice or a lost manager or child", () => {
    expect(verdict(with_({ reads: { message: 2, task: 1 } })).detail).toContain("the message was read 2 times");
    expect(verdict(with_({ reads: { message: 0, task: 2 } })).detail).toContain("the message was never read; the task was given 2 times");
    expect(verdict(with_({ links: { managerKept: false, manager: null, childKept: false, childManager: "agent-x" } })).detail)
      .toContain("its manager changed (none); its child left it (agent-x)");
  });

  test("fails a switch that reported done while the agent kept its account", () => {
    expect(verdict(with_({ finalAccount: "ada" })).detail).toMatch(/^the switch reported done after 42 s, but the agent runs on ada\./u);
  });

  test("tells a sentence a person can act on from a bare code", () => {
    expect(saysWhy(REASON)).toBe(true);
    expect(saysWhy("agent_runtime_source_busy: agent_working")).toBe(false);
    expect(saysWhy("")).toBe(false);
    expect(saysWhy("the backend request exceeded its deadline", { bare: true })).toBe(false);
  });

  test("prints one aligned line per case", () => {
    expect(verdictLine("codex-chat", { outcome: "not_switched", detail: "x" })).toBe("codex-chat             NOT SWITCHED  x");
  });
});
