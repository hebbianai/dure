import { randomUUID } from "node:crypto";
import { performBackendProfileRequest } from "./backend-transport.mjs";

/** The backend checks what its host keeps a planned Run from doing. */
export const HOST_CHECK_CAPABILITY = "agent_spawn.host_check.v1";
const HOST_CHECK_DEADLINE_MS = 5_000;

/** What each warning means, and whose Runs can have it. */
const HOST_WARNINGS = Object.freeze({
  codex_sandbox_unavailable: {
    providerId: "codex",
    message: "Codex can't start its sandbox on the execution host, so the commands this Run tries there, " +
      "even ones that only read, fail or wait until a person approves them. " +
      "To set the host up, see https://learn.chatgpt.com/docs/sandboxing.",
  },
});

/**
 * What the planned Run's host keeps it from doing, as `{ code, message }`.
 * Advice only: a backend that can't check, or doesn't answer in time, gives
 * none, and a warning only a newer CLI can explain is left out.
 */
export async function readHostWarnings({ backend, requestBackend = performBackendProfileRequest, receipt, deadlineMs }) {
  const { providerId } = receipt.plan.request;
  if (!backend?.profile?.expected?.capabilities?.includes(HOST_CHECK_CAPABILITY) ||
      !Object.values(HOST_WARNINGS).some((warning) => warning.providerId === providerId)) return [];
  try {
    const { result } = await requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation: "agent_spawn.host_check",
      requiredCapabilities: [HOST_CHECK_CAPABILITY],
      body: { schemaVersion: 1, operationId: receipt.operationId },
    }, { ...backend.transportOptions, deadlineMs: Math.min(deadlineMs ?? HOST_CHECK_DEADLINE_MS, HOST_CHECK_DEADLINE_MS) });
    if (result?.schemaVersion !== 1 || result.operationId !== receipt.operationId || !Array.isArray(result.warnings)) return [];
    return result.warnings.filter((code) => Object.hasOwn(HOST_WARNINGS, code))
      .map((code) => ({ code, message: HOST_WARNINGS[code].message }));
  } catch {
    return [];
  }
}
