import { expect, test } from "vitest";
import { AGENT_BUSY_REASONS } from "../cli/lib/contracts/agent-busy-reasons.mjs";
import { AGENT_LOGIN_FAILURES } from "../cli/lib/contracts/agent-login-failures.mjs";
import { withSourceBusyGuidance } from "../cli/lib/runtime-source-busy.mjs";

// The backend keeps a session whose own login failed with these reason
// codes. Rust's `login_failure_codes_are_the_clients_list` reads the same
// module, so the list, the CLI's words and the desktop app's can't drift
// apart (#2662).

const kept = (reasonCode) => withSourceBusyGuidance(
  Object.assign(new Error("kept"), { code: "agent_runtime_source_retained", reasonCode }), "codex").message;

test("a session kept for its own login is never kept for a busy reason", () => {
  expect(AGENT_LOGIN_FAILURES.length).toBeGreaterThan(0);
  expect(new Set(AGENT_LOGIN_FAILURES).size).toBe(AGENT_LOGIN_FAILURES.length);
  for (const reason of AGENT_LOGIN_FAILURES) expect(AGENT_BUSY_REASONS, reason).not.toContain(reason);
});

test("the CLI words each login failure its own way", () => {
  const words = AGENT_LOGIN_FAILURES.map(kept);
  for (const [index, message] of words.entries()) {
    expect(message, AGENT_LOGIN_FAILURES[index]).not.toBe(kept("agent_unknown_reason"));
  }
  expect(new Set(words).size).toBe(AGENT_LOGIN_FAILURES.length);
});
