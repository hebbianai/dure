import { expect, test } from "vitest";
import { AGENT_BUSY_REASONS } from "../cli/lib/contracts/agent-busy-reasons.mjs";
import {
  AGENT_LOGIN_FAILURES, OWN_LOGIN_REFUSALS, OWN_LOGIN_WORDS, RESUME_LOGIN_REFUSALS, clearsBySwitchingAgain,
  ownLoginFailure, resumeLoginFailure,
} from "../cli/lib/contracts/agent-login-failures.mjs";
import { withOwnLoginGuidance, withSourceBusyGuidance } from "../cli/lib/runtime-source-busy.mjs";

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

test("each login failure has the words the CLI says and the backend tells a parent Agent", () => {
  expect(Object.keys(OWN_LOGIN_WORDS)).toEqual([...AGENT_LOGIN_FAILURES]);
  for (const failure of AGENT_LOGIN_FAILURES) expect(kept(failure), failure).toContain(OWN_LOGIN_WORDS[failure]);
});

test("a refusal of the session's own login before anything stops names one of those failures", () => {
  const refusals = Object.entries(OWN_LOGIN_REFUSALS);
  expect(refusals.length).toBeGreaterThan(0);
  for (const [code, failure] of refusals) {
    expect(AGENT_LOGIN_FAILURES, code).toContain(failure);
    expect(ownLoginFailure(code), code).toBe(failure);
    const message = withOwnLoginGuidance({ code: "backend_transport_remote_error", remoteCode: code,
      message: "the backend rejected the request" }).message;
    expect(message, code).not.toBe("the backend rejected the request");
    // The check comes before the stop; the caller adds what else it knows.
    expect(message, code).toContain("Nothing was stopped.");
  }
  for (const other of ["provider_credential_profile_conflict", "toString", "", undefined]) {
    expect(ownLoginFailure(other), String(other)).toBeUndefined();
  }
});

test("a Resume's reason names one of those failures, and a code nobody listed names none", () => {
  for (const failure of AGENT_LOGIN_FAILURES) expect(resumeLoginFailure(failure), failure).toBe(failure);
  for (const [code, failure] of Object.entries(RESUME_LOGIN_REFUSALS)) {
    expect(AGENT_LOGIN_FAILURES, code).toContain(failure);
    expect(resumeLoginFailure(code), code).toBe(failure);
  }
  for (const other of ["agent_future_login_reason", "agent_working", "toString", "", undefined, 7]) {
    expect(resumeLoginFailure(other), String(other)).toBeUndefined();
  }
});

test("Claude's Resume codes don't change what the other callers read", () => {
  for (const code of Object.keys(RESUME_LOGIN_REFUSALS)) expect(ownLoginFailure(code), code).toBeUndefined();
});

test("only a login registered again clears by switching to its account again", () => {
  expect(AGENT_LOGIN_FAILURES.filter(clearsBySwitchingAgain)).toEqual(["managed_provider_credential_stale"]);
});
