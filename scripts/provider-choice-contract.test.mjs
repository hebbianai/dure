import { afterEach, expect, it, vi } from "vitest";
import { KNOWN_CONTROL_PLANE_CAPABILITIES } from "../cli/lib/control-plane-contract.mjs";
import { validAccountLimit } from "../cli/lib/contracts/launch-account.mjs";
import {
  PROVIDER_CHOICE, PROVIDER_CHECKING, allFullUntil, prepareWithProviderCheck, providerCheckIncomplete, providerRefusal,
  validProviderNotice, waitForProviderCheck,
} from "../cli/lib/contracts/launch-provider.mjs";
import { validAutomaticSelection } from "../cli/lib/contracts/provider-launch-selection.mjs";

const system = { kind: "provider_default" };
const selected = { kind: "credential_reference", reference_id: "east", credential_generation: "v1" };
const full = { providerId: "claude", executionProfile: selected, reason: "limit",
  limit: { window: "weekly", resetsAtMs: 8_000 } };
const unfinished = { providerId: "codex", executionProfile: system, reason: "unconfirmed" };
const room = { reason: "room", window: "5h", leftPercent: 31 };
const refused = "agent_spawn_no_provider_room";
const checking = { code: "agent_spawn_provider_checking" };
const options = { refusalCode: (error) => error.code, deadlineMs: 15_000 };
const body = { idempotencyKey: "one", providerId: "auto", prepareOnly: true, model: "large", effort: "high",
  permissionOverride: "require_approvals" };

afterEach(() => vi.useRealTimers());

it("uses an existing capability for selection and a refusal code while checking", () => {
  expect(KNOWN_CONTROL_PLANE_CAPABILITIES).toContain(PROVIDER_CHOICE);
  expect(PROVIDER_CHECKING).toBe(checking.code);
  expect(KNOWN_CONTROL_PLANE_CAPABILITIES).not.toContain(PROVIDER_CHECKING);
});

it("keeps unresolved logins separate from exhaustion on both sides of an update", () => {
  const mixed = { logins: [full, unfinished], nextRoomAtMs: 8_000 };
  expect(providerCheckIncomplete(refused, mixed)).toBe(true);
  expect(providerCheckIncomplete(checking.code, undefined)).toBe(true);
  expect(providerCheckIncomplete(refused, { logins: [full] })).toBe(false);
  expect(allFullUntil(mixed, 5_000)).toBeUndefined();
  expect(allFullUntil({ ...mixed, logins: [full] }, 5_000)).toBe(8_000);
  expect(allFullUntil({ ...mixed, logins: [full] }, 9_000)).toBeUndefined();
  const limit = { ...full.limit, resetsAtMs: null };
  const logins = [{ ...full, limit }];
  expect(providerRefusal({ logins, internal: true })).toEqual({ logins });
  expect(validAccountLimit(limit)).toBe(false);
  expect(providerRefusal(null)).toEqual({});
  expect(providerRefusal({ logins: [{ ...full, accountName: "untrusted\nline" }] })).toEqual({});
  expect(providerRefusal({ logins: [{ ...full, unexpected: true }] })).toEqual({});
});

it("accepts only a checked service, preserves a named model and never selects another quota group", () => {
  expect(validAutomaticSelection("codex", system, "large", "large")).toBe(true);
  expect(validAutomaticSelection("claude", selected, "small", "large")).toBe(false);
  expect(validAutomaticSelection("antigravity", selected, "gemini-test")).toBe(true);
  expect(validAutomaticSelection("antigravity", selected, "gemini-test", "gemini-other")).toBe(false);
  expect(validAutomaticSelection("antigravity", selected, "claude-test")).toBe(false);
  expect(validAutomaticSelection("antigravity", system, "gemini-test")).toBe(false);
  expect(validAutomaticSelection("grok", selected, undefined)).toBe(false);
  expect(validAutomaticSelection("kimi", selected, undefined)).toBe(false);
});

it("only reports a figure for a measured window, and only unconfirmed logins as left out", () => {
  expect(validProviderNotice({ ...room, leftOut: [unfinished] })).toBe(true);
  expect(validProviderNotice({ ...room, leftOut: [full] })).toBe(false);
  expect(validProviderNotice({ ...room, leftPercent: 101 })).toBe(false);
  expect(validProviderNotice({ ...room, reason: "only_login" })).toBe(false);
  expect(validProviderNotice({ reason: "only_login", accountName: null })).toBe(true);
  expect(validProviderNotice({ reason: "planned" })).toBe(true);
});

it("uses one preparation key and only the time remaining after the first check and wait", async () => {
  vi.useFakeTimers();
  const send = vi.fn().mockImplementationOnce(async () => {
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    throw checking;
  }).mockResolvedValueOnce("planned");
  const onChecking = vi.fn();
  const result = prepareWithProviderCheck(body, send, { ...options, onChecking });
  await vi.advanceTimersByTimeAsync(4_499);
  expect(onChecking).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1);
  await expect(result).resolves.toBe("planned");
  expect(send.mock.calls).toEqual([[body, 15_000], [body, 10_500]]);
});

it("hands the second checking refusal back without an automatic third attempt", async () => {
  vi.useFakeTimers();
  const send = vi.fn().mockRejectedValue(checking);
  const result = expect(prepareWithProviderCheck(body, send, options)).rejects.toBe(checking);
  await vi.runAllTimersAsync();
  await result;
  expect(send).toHaveBeenCalledTimes(2);
});

it("cancels pending reads and preparation when the user changes the choice", async () => {
  vi.useFakeTimers();
  const controller = new AbortController();
  const signal = controller.signal;
  const send = vi.fn().mockRejectedValue(checking);
  const read = waitForProviderCheck(signal);
  const prepare = prepareWithProviderCheck(body, send, { ...options, signal });
  await vi.advanceTimersByTimeAsync(100);
  controller.abort();
  await expect(read).rejects.toBe(signal.reason);
  await expect(prepare).rejects.toBe(signal.reason);
  expect(vi.getTimerCount()).toBe(0);
  expect(send).toHaveBeenCalledTimes(1);
});

it.each([
  [{ prepareOnly: false }, checking],
  [{ idempotencyKey: "" }, checking],
  [{ providerId: "claude" }, checking],
  [{ accountChoice: "fixed" }, checking],
  [{ executionProfile: selected }, checking],
  [{}, { code: "backend_request_deadline_exceeded" }],
  [{}, { code: "backend_transport_timeout" }],
  [{}, { code: refused, logins: [full, unfinished] }],
  [{}, { code: refused, logins: [full] }],
  [{}, { code: "prompt_delivery_uncertain" }],
])("never repeats an explicit choice, launch, legacy refusal or uncertain write %j %j", async (changes, error) => {
  const send = vi.fn().mockRejectedValue(error);
  await expect(prepareWithProviderCheck({ ...body, ...changes }, send, options)).rejects.toBe(error);
  expect(send).toHaveBeenCalledTimes(1);
});

it("does not repeat after a switch to a manual provider or a new key", async () => {
  vi.useFakeTimers();
  for (const change of [{ providerId: "claude" }, { idempotencyKey: "another" }]) {
    const draft = { ...body };
    const send = vi.fn().mockRejectedValue(checking);
    const result = expect(prepareWithProviderCheck(draft, send, options)).rejects.toBe(checking);
    await vi.advanceTimersByTimeAsync(100);
    Object.assign(draft, change);
    await vi.runAllTimersAsync();
    await result;
    expect(send).toHaveBeenCalledTimes(1);
  }
});

it("does not wait beyond an explicit deadline", async () => {
  const send = vi.fn().mockRejectedValue(checking);
  await expect(prepareWithProviderCheck(body, send, { ...options, deadlineMs: 2_999 })).rejects.toBe(checking);
  expect(send).toHaveBeenCalledTimes(1);
});
