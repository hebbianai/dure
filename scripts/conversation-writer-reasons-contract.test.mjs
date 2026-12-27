import { expect, test } from "vitest";
import { AGENT_BUSY_REASONS } from "../cli/lib/contracts/agent-busy-reasons.mjs";
import { AGENT_LOGIN_FAILURES } from "../cli/lib/contracts/agent-login-failures.mjs";
import { CONVERSATION_WRITER_REASONS } from "../cli/lib/contracts/conversation-writer-reasons.mjs";
import { withSourceBusyGuidance } from "../cli/lib/runtime-source-busy.mjs";

// The backend keeps a session whose conversation another session holds with
// these reason codes. Rust's `writer_reasons_are_the_clients_list` reads the
// same module, so the backend's codes and the CLI's words can't drift apart
// (#2880).

const kept = (reasonCode) => withSourceBusyGuidance(
  Object.assign(new Error("kept"), { code: "agent_runtime_source_retained", reasonCode }), "claude").message;

test("the CLI words each reason another session's hold kept the session for", () => {
  expect(CONVERSATION_WRITER_REASONS.length).toBeGreaterThan(0);
  const words = CONVERSATION_WRITER_REASONS.map(kept);
  for (const [index, message] of words.entries()) {
    const reason = CONVERSATION_WRITER_REASONS[index];
    expect(message, reason).not.toBe(kept("agent_unknown_reason"));
    expect(message, reason).toContain("Nothing was stopped or changed.");
    expect(AGENT_BUSY_REASONS, reason).not.toContain(reason);
    expect(AGENT_LOGIN_FAILURES, reason).not.toContain(reason);
  }
  expect(new Set(words).size).toBe(CONVERSATION_WRITER_REASONS.length);
});
