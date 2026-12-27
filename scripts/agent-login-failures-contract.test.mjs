import { expect, test } from "vitest";
import { AGENT_BUSY_REASONS } from "../cli/lib/contracts/agent-busy-reasons.mjs";
import {
  AGENT_LOGIN_FAILURES, OWN_LOGIN_REFUSALS, OWN_LOGIN_WORDS, PENDING_CHECK_WORDS, PREPARATION_CHECK_WORDS,
  RESUME_LOGIN_REFUSALS, clearsBySwitchingAgain, ownLoginFailure, ownLoginWords, pendingLoginWords, preparationCheck,
  resumeLoginFailure,
} from "../cli/lib/contracts/agent-login-failures.mjs";
import { ownLoginPending, withOwnLoginGuidance, withSourceBusyGuidance } from "../cli/lib/runtime-source-busy.mjs";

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

// A login that can't be used names the check of its account's folder that
// failed beside its code. Rust's `each_check_is_worded_as_the_clients_word_it`
// reads these words and the backend's closed list (#2662).
test("a check of the account's folder words what fixes it, never where", () => {
  const checks = Object.keys(PREPARATION_CHECK_WORDS);
  expect(checks.length).toBe(11);
  for (const check of checks) {
    const words = PREPARATION_CHECK_WORDS[check];
    expect(words, check).toMatch(/^[a-zD].*, so .+\.$/u);
    expect(words, check).not.toMatch(/[/~]/u);
    expect(preparationCheck(check), check).toBe(check);
    expect(ownLoginWords("managed_provider_credential_unavailable", check), check)
      .toBe(`The session's account can't be used on this backend: ${words}`);
    const refused = withOwnLoginGuidance({ code: "backend_transport_remote_error",
      remoteCode: "provider_credential_profile_unavailable", reasonCheck: check, message: "refused" }).message;
    expect(refused, check).toContain(`${words} Nothing was stopped.`);
  }
  // Only a login that can't be used names one, and only one listed.
  for (const failure of AGENT_LOGIN_FAILURES.filter((failure) => failure !== "managed_provider_credential_unavailable")) {
    expect(ownLoginWords(failure, checks[0]), failure).toBe(OWN_LOGIN_WORDS[failure]);
  }
  for (const other of ["provider_account_login_v9", "toString", "", undefined, 7]) {
    expect(preparationCheck(other), String(other)).toBeUndefined();
    expect(ownLoginWords("managed_provider_credential_unavailable", other), String(other))
      .toBe(OWN_LOGIN_WORDS.managed_provider_credential_unavailable);
  }
});

// A change the backend already admitted names the check its new login
// failed as `pendingCheck`: the same closed list, worded as what the change
// waits on, which it finishes by itself (#2662).
test("a check an admitted change waits on words the fix in place, never a retry", () => {
  expect(Object.keys(PENDING_CHECK_WORDS)).toEqual(Object.keys(PREPARATION_CHECK_WORDS));
  for (const [check, words] of Object.entries(PENDING_CHECK_WORDS)) {
    expect(words, check).toMatch(/^[a-z].+\.$/u);
    // Signing in again is a fix in place; doing the change again is not.
    expect(words, check).not.toMatch(/[/~]|try|nothing|remove|add|different name|(switch|move|run|change|command) again/iu);
    expect(pendingLoginWords("managed_provider_credential_unavailable", check), check).toBe(words);
    expect(ownLoginPending({ code: "backend_transport_remote_error",
      remoteCode: "provider_credential_profile_unavailable", pendingCheck: check }), check).toBe(words);
    // `reasonCheck` is a refusal before admission, not this.
    expect(ownLoginPending({ remoteCode: "provider_credential_profile_unavailable", reasonCheck: check }), check)
      .toBeUndefined();
  }
  for (const failure of AGENT_LOGIN_FAILURES.filter((failure) => failure !== "managed_provider_credential_unavailable")) {
    expect(pendingLoginWords(failure, "credential_file_untrusted"), failure).toBeUndefined();
  }
  for (const other of ["provider_account_login_v9", "toString", "", undefined, 7]) {
    expect(pendingLoginWords("managed_provider_credential_unavailable", other), String(other)).toBeUndefined();
  }
});
