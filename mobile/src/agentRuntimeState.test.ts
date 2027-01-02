import { describe, expect, it } from "vitest";
import { viewportFrameRecord } from "@/test/terminalRecordFixtures";
import { approvalIdentity, parseAgentRuntimeRecord } from "./agentRuntimeState";

const encode = (value: unknown): Uint8Array => new TextEncoder().encode(JSON.stringify(value));

function runtimeRecord(payload: Record<string, unknown>): Uint8Array {
  return encode({
    kind: "control",
    body: { kind: "agent_runtime_state", payload },
  });
}

const FULL_PAYLOAD = {
  terminal_epoch: "epoch-1",
  revision: "2",
  observed_through_output_seq: "1",
  lifecycle: "running",
  activity: "waiting",
  attention: "approval_required",
  attention_id: "appr-1",
  source: "provider_event",
  turn_completed_count: "3",
};

describe("parseAgentRuntimeRecord", () => {
  it("parses the relayed agent_runtime_state control record", () => {
    expect(parseAgentRuntimeRecord(runtimeRecord(FULL_PAYLOAD))).toEqual({
      lifecycle: "running",
      activity: "waiting",
      attention: "approval_required",
      attentionId: "appr-1",
      revision: "2",
      turnCompletedCount: "3",
    });
  });

  /**
   * The Host omits `turn_completed_count` when it is zero and documents that
   * absence means zero; parsing it as unknown made the first finished turn
   * (0→1) invisible to the counter.
   */
  it("leaves out an absent attention id and reads an absent turn counter as zero", () => {
    const { attention_id: _id, turn_completed_count: _count, ...rest } = FULL_PAYLOAD;
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...rest, attention: "none" }))).toEqual({
      lifecycle: "running",
      activity: "waiting",
      attention: "none",
      revision: "2",
      turnCompletedCount: "0",
    });
  });

  it("reads what a pending approval asks, and leaves malformed content out", () => {
    const request = {
      tool_name: "Bash",
      summary: "cargo test\n  --all",
      choices: ["approve", "approve_always", "deny"],
      dialog_name: "approve Bash: cargo test --all",
      whole: true,
    };
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, approval_request: request }))?.approvalRequest).toEqual({
      toolName: "Bash",
      summary: "cargo test\n  --all",
      choices: ["approve", "approve_always", "deny"],
      dialogName: "approve Bash: cargo test --all",
      whole: true,
    });
    // What "Always allow" saves, as the Host read it from the dialog (#2078).
    const always = { ...request, choices: ["approve", "deny"], always: { rule: "Bash(*)" } };
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, approval_request: always }))?.approvalRequest
        ?.alwaysRule,
    ).toBe("Bash(*)");
    for (const unreadable of [{ rule: "" }, { rule: "Bash(\u202e*)" }, "Bash(*)"]) {
      expect(
        parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, approval_request: { ...always, always: unreadable } }))
          ?.approvalRequest,
      ).not.toHaveProperty("alwaysRule");
    }
    // Why the agent asks, as the Host read it from the dialog (#2704).
    const reason = "Dangerous rm operation on '*'";
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, approval_request: { ...request, reason } }))
        ?.approvalRequest?.reason,
    ).toBe(reason);
    // A Host that names no dialog leaves the answer to the terminal.
    const { dialog_name: _name, ...older } = request;
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, approval_request: older }))?.approvalRequest?.choices,
    ).toEqual([]);
    for (const malformed of [
      "Bash",
      { ...request, tool_name: "" },
      { ...request, summary: "a\u001b[2J" },
      { ...request, choices: ["approve"] },
      { ...request, choices: ["approve", "maybe", "deny"] },
    ]) {
      const parsed = parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, approval_request: malformed }));
      expect(parsed?.attention).toBe("approval_required");
      expect(parsed?.approvalRequest).toBeUndefined();
    }
    // Only an approval carries one.
    const { attention_id: _id, ...rest } = FULL_PAYLOAD;
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...rest, attention: "none", approval_request: request }))?.approvalRequest,
    ).toBeUndefined();
  });

  it("reads what a pending question asks, and leaves malformed content out", () => {
    const asks = { ...FULL_PAYLOAD, attention: "input_required", attention_id: "attention-4" };
    const question = {
      header: "Checks",
      question: "Which checks run?",
      options: [{ label: "Lint", description: "Seconds" }, { label: "Tests" }],
      multi_select: true,
      other_answer: true,
    };
    const request = { questions: [question], dialog_name: "answer: Which checks run?" };
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...asks, question_request: request }))?.questionRequest).toEqual({
      questions: [
        {
          header: "Checks",
          question: "Which checks run?",
          options: [{ label: "Lint", description: "Seconds" }, { label: "Tests" }],
          multiSelect: true,
          otherAnswer: true,
        },
      ],
      dialogName: "answer: Which checks run?",
    });
    for (const malformed of ["Which?", { questions: [] }, { questions: ["Which?"] }, { questions: [{ ...question, question: "" }] }]) {
      const parsed = parseAgentRuntimeRecord(runtimeRecord({ ...asks, question_request: malformed }));
      expect(parsed?.attention).toBe("input_required");
      expect(parsed?.questionRequest).toBeUndefined();
    }
    // Only an input wait carries one.
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, question_request: request }))?.questionRequest,
    ).toBeUndefined();
  });

  it("reads a sign-in gate beside its input request and drops it anywhere else", () => {
    const signedOut = {
      ...FULL_PAYLOAD,
      attention: "input_required",
      attention_id: "attention-5",
      startup_gate: "login",
    };
    expect(parseAgentRuntimeRecord(runtimeRecord(signedOut))?.startupGate).toBe("login");
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...signedOut, attention: "error" }))?.startupGate,
    ).toBeUndefined();
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...signedOut, startup_gate: "trust_v9" }))
        ?.startupGate,
    ).toBeUndefined();
  });

  it("reads turn_failure only beside a running error and drops unknown reasons (#4724)", () => {
    const failed = { ...FULL_PAYLOAD, attention: "error", attention_id: "err-1" };
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...failed, turn_failure: "usage_limit" }))?.turnFailure,
    ).toBe("usage_limit");
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...failed, turn_failure: "rate_limit" }))?.turnFailure,
    ).toBe("rate_limit");
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...failed, turn_failure: "provider_error" }))?.turnFailure,
    ).toBe("provider_error");
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...failed, turn_failure: "future_reason" }))?.turnFailure,
    ).toBeUndefined();
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, attention: "none", turn_failure: "usage_limit" }))
        ?.turnFailure,
    ).toBeUndefined();
  });

  /** #1036: the Host's wait for messages unsent text holds, with its count. */
  it("reads the held messages and the Host's reason for its input wait, and drops them when malformed", () => {
    const held = {
      ...FULL_PAYLOAD,
      attention: "input_required",
      attention_id: "attention-6",
      input_reason: "held_prompts",
      held_prompts: { count: "624", since_unix_ms: "1700000000000" },
    };
    expect(parseAgentRuntimeRecord(runtimeRecord(held))).toMatchObject({
      inputReason: "held_prompts",
      heldPrompts: { count: 624 },
    });
    // A count only, below the grace: no reason, still the count.
    const counted = parseAgentRuntimeRecord(
      runtimeRecord({ ...held, attention: "none", attention_id: undefined, input_reason: undefined }),
    );
    expect(counted?.inputReason).toBeUndefined();
    expect(counted?.heldPrompts).toEqual({ count: 624 });
    // A malformed count is no count, so the reason it rides beside goes too.
    for (const count of [624, "0", "06", "x"]) {
      const malformed = parseAgentRuntimeRecord(
        runtimeRecord({ ...held, held_prompts: { count, since_unix_ms: "1" } }),
      );
      expect(malformed?.heldPrompts).toBeUndefined();
      expect(malformed?.inputReason).toBeUndefined();
      expect(malformed?.attention).toBe("input_required");
    }
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...held, input_reason: "terminal_dialog" }))?.inputReason,
    ).toBe("terminal_dialog");
    expect(
      parseAgentRuntimeRecord(runtimeRecord({ ...held, input_reason: "signed_out" }))?.inputReason,
    ).toBeUndefined();
  });

  it("reads the Host's no-output time without losing the runtime to an unreadable time", () => {
    const working = { ...FULL_PAYLOAD, activity: "working", attention: "none" };
    const before = parseAgentRuntimeRecord(runtimeRecord(working));
    const read = (quiet_since_unix_ms: unknown) =>
      parseAgentRuntimeRecord(runtimeRecord({ ...working, quiet_since_unix_ms }));
    expect(read(1_700_000_000_000)).toEqual({ ...before, quietSinceMs: 1_700_000_000_000 });
    for (const invalid of [0, -1, "123", {}, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      expect(read(invalid)).toStrictEqual(before);
    }
  });

  /** The chat sends during a turn only on the program's own word that it works. */
  it("reads the program's reported state, and anything else as no report", () => {
    const working = { ...FULL_PAYLOAD, activity: "working", attention: "none" };
    const status = { state: "working", app: "claude-code", message: "Reading files" };
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...working, program_status: status }))?.programStatus).toBe(
      "working",
    );
    for (const unread of [undefined, null, "working", { state: "thinking" }, { app: "claude-code" }]) {
      const parsed = parseAgentRuntimeRecord(runtimeRecord({ ...working, program_status: unread }));
      expect(parsed?.activity).toBe("working");
      expect(parsed?.programStatus).toBeUndefined();
    }
  });

  /** The chat sends a new prompt to an agent whose turn ended with work left running. */
  it("reads background work only beside working", () => {
    const working = { ...FULL_PAYLOAD, activity: "working", attention: "none" };
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...working, background_work: true }))?.backgroundWork).toBe(true);
    for (const [payload, value] of [
      [working, false],
      [working, "true"],
      [{ ...working, activity: "waiting" }, true],
    ] as const) {
      expect(
        parseAgentRuntimeRecord(runtimeRecord({ ...payload, background_work: value }))?.backgroundWork,
      ).toBeUndefined();
    }
  });

  it("returns null for viewport bytes", () => {
    const record = viewportFrameRecord({
      terminalEpoch: "epoch-1",
      stateRevision: 1n,
      throughOutputSeq: 1n,
      texts: ["ready"],
    });
    expect(parseAgentRuntimeRecord(record)).toBeNull();
  });

  it("returns null for JSON that is not a control record", () => {
    expect(parseAgentRuntimeRecord(encode({ kind: "closed", message: "bye" }))).toBeNull();
    expect(parseAgentRuntimeRecord(encode([1, 2]))).toBeNull();
    expect(parseAgentRuntimeRecord(encode(null))).toBeNull();
  });

  it("returns null for exit and error control records", () => {
    expect(
      parseAgentRuntimeRecord(
        encode({ kind: "control", body: { kind: "exit", payload: { reason: "done" } } }),
      ),
    ).toBeNull();
    expect(
      parseAgentRuntimeRecord(
        encode({ kind: "control", body: { kind: "error", payload: { message: "boom" } } }),
      ),
    ).toBeNull();
  });

  it("returns null for a runtime record whose payload is off-shape", () => {
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, attention: "shrug" }))).toBeNull();
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, revision: 2 }))).toBeNull();
    expect(parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, attention_id: 7 }))).toBeNull();
    expect(
      parseAgentRuntimeRecord(encode({ kind: "control", body: { kind: "agent_runtime_state" } })),
    ).toBeNull();
  });

  it("never throws on malformed bytes", () => {
    expect(parseAgentRuntimeRecord(new TextEncoder().encode("{not json"))).toBeNull();
    expect(parseAgentRuntimeRecord(new Uint8Array([0xff, 0xfe]))).toBeNull();
  });
});

describe("approvalIdentity", () => {
  const parsed = (payload: Record<string, unknown>) => {
    const state = parseAgentRuntimeRecord(runtimeRecord({ ...FULL_PAYLOAD, ...payload }));
    if (!state) throw new Error("record expected to parse");
    return state;
  };

  it("is the Host's attention id while an approval is pending, and nothing otherwise", () => {
    expect(approvalIdentity(parsed({}))).toBe("appr-1");
    expect(approvalIdentity(parsed({ attention: "none", attention_id: undefined }))).toBeUndefined();
    expect(approvalIdentity(parsed({ attention: "input_required", attention_id: "q-1" }))).toBeUndefined();
  });

  it("tells an unnamed approval apart by its revision", () => {
    expect(approvalIdentity(parsed({ attention_id: undefined }))).toBe("revision:2");
    expect(approvalIdentity(parsed({ attention_id: undefined, revision: "3" }))).toBe("revision:3");
  });
});
