// Whether automatic account recovery may move one Agent. The backend owns the
// pin: `dure run --no-recovery` sets it before the Run starts and
// `dure runs recovery` changes it later. A pinned Agent stays on its account;
// at its limit it waits for the reset when the policy continues after one.
// Turning recovery on lets it move even off an account the recovery list
// leaves out, where it otherwise stays the same way.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";

/** Organization boundary, recovery groups and per-Agent pins. */
export const RECOVERY_BOUNDARY_CAPABILITY = "account_recovery.boundary.v1";
export const RECOVERY_SWITCHES = Object.freeze(["on", "off"]);

const PIN_GET = "agent_recovery.pin.get";
const PIN_PUT = "agent_recovery.pin.put";

/** Why this backend can't keep an Agent on its account, or null. */
export const recoveryPinUnsupported = (backend) =>
  backendCapabilityUnsupported(backend, RECOVERY_BOUNDARY_CAPABILITY,
    "keep an Agent on its account during automatic recovery");

// `kept` says why recovery would keep the Agent on its account at its next
// limit: "pinned", or "unlisted" for a registered account the recovery list
// leaves out. Absent when recovery may move it, and from older backends; a
// reason a newer backend adds still reads as kept.
function validPin(value, agentId) {
  return value?.schemaVersion === 1 && value.agentId === agentId && typeof value.pinned === "boolean" &&
    (value.pinned ? Number.isSafeInteger(value.pinnedAtMs) && value.pinnedAtMs >= 0 : value.pinnedAtMs === null) &&
    (value.kept === undefined || (typeof value.kept === "string" && value.kept !== ""));
}

/** The Agent's pin; with `pinned`, records it first. */
export async function requestRecoveryPin({ backend, requestBackend, agentId, pinned }) {
  const refused = recoveryPinUnsupported(backend);
  if (refused) return { error: refused };
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: pinned === undefined ? PIN_GET : PIN_PUT,
    requiredCapabilities: [RECOVERY_BOUNDARY_CAPABILITY],
    body: { schemaVersion: 1, agentId, ...(pinned === undefined ? {} : { pinned }) },
  }, backend.transportOptions);
  if (!validPin(response.result, agentId) ||
      (pinned !== undefined && response.result.pinned !== pinned)) {
    throw Object.assign(new Error("The backend returned an invalid recovery pin."), { code: "runs_response_invalid" });
  }
  return { pin: response.result };
}

export function formatRecoveryPin(pin, name) {
  const state = pin.pinned ? `off (kept on its account since ${new Date(pin.pinnedAtMs).toISOString()})`
    : pin.kept === "unlisted" ? "off (its account is not on the recovery list; on lets recovery move it)"
    : pin.kept ? "off (kept on its account)"
    : "on";
  return `${name}: automatic account recovery ${state}`;
}
