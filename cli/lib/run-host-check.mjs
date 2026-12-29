import { randomUUID } from "node:crypto";
import { AGENT_SPAWN_UNATTENDED_CAPABILITY } from "./agent-start-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";

/** The backend checks what its host keeps a planned Run from doing. */
export const HOST_CHECK_CAPABILITY = "agent_spawn.host_check.v1";
const HOST_CHECK_DEADLINE_MS = 5_000;

const SANDBOX_CAUSES = Object.freeze({
  bubblewrap_missing: "bubblewrap (bwrap), which it needs for that, isn't installed there",
  bubblewrap_refused: "the host doesn't let bubblewrap (bwrap) create one",
});

/** What each warning means, and which Runs can have it. A cause only a newer
 * CLI can explain is left out. */
const HOST_WARNINGS = Object.freeze({
  gemini_extension_missing: {
    concerns: ({ providerId }) => providerId === "gemini",
    message: () => "Dure doesn't see this Gemini agent's turns or approvals yet. The person installs Dure's extension from the agent's line in Work.",
  },
  codex_sandbox_unavailable: {
    concerns: ({ providerId }) => providerId === "codex",
    message: ({ host, cause }) => `Codex can't start its sandbox on ${host}` +
      `${Object.hasOwn(SANDBOX_CAUSES, cause) ? `: ${SANDBOX_CAUSES[cause]}` : ""}. ` +
      "Until that's fixed, every command this Run tries there, even one that only reads, " +
      "fails or waits for a person to approve it.",
  },
  code_mode_not_agreed: {
    // Claude asks a person who starts it.
    concerns: ({ providerId, parent, parentAgent, parentClient }, unattended) => providerId === "claude" &&
      Boolean(unattended || (parent ?? parentAgent ?? parentClient)),
    message: ({ host }) => `This agent works without Code Mode, because its Claude account on ${host} hasn't agreed to it. ` +
      "To agree once for the account, a person starts a Claude terminal agent on it in the Dure app and answers Yes there.",
  },
});

export function hostName({ id, transport }) {
  return transport.kind === "local" ? "this computer" : transport.host ?? id;
}

/**
 * What the planned Run's host keeps it from doing, as `{ code, cause, message }`.
 * Advice only: a backend that can't check, or doesn't answer in time, gives
 * none, and a warning only a newer CLI can explain is left out.
 */
export async function readHostWarnings({ backend, requestBackend = performBackendProfileRequest, receipt, deadlineMs, accountWarning, unattended = false }) {
  const check = accountWarning || Object.values(HOST_WARNINGS).some(({ concerns }) => concerns(receipt.plan.request, unattended));
  const findings = check && backend?.profile?.expected?.capabilities?.includes(HOST_CHECK_CAPABILITY)
    ? await hostFindings(backend, requestBackend, receipt, deadlineMs, unattended) : [];
  const warnings = findings.filter((warning) => Object.hasOwn(HOST_WARNINGS, warning?.code))
    .map(({ code, cause }) => ({ code, cause, message: HOST_WARNINGS[code].message({ host: hostName(backend.profile), cause }) }));
  if (accountWarning) warnings.unshift(accountWarning(findings.some((warning) => warning?.code === "parent_account")));
  return warnings;
}

async function hostFindings(backend, requestBackend, receipt, deadlineMs, unattended) {
  try {
    const { result } = await requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation: "agent_spawn.host_check",
      requiredCapabilities: [HOST_CHECK_CAPABILITY, ...(unattended ? [AGENT_SPAWN_UNATTENDED_CAPABILITY] : [])],
      body: { schemaVersion: 1, operationId: receipt.operationId, ...(unattended ? { unattended } : {}) },
    }, { ...backend.transportOptions, deadlineMs: Math.min(deadlineMs ?? HOST_CHECK_DEADLINE_MS, HOST_CHECK_DEADLINE_MS) });
    if (result?.schemaVersion !== 1 || result.operationId !== receipt.operationId || !Array.isArray(result.warnings)) return [];
    return result.warnings;
  } catch {
    return [];
  }
}
