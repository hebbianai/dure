// Whether one Agent stays awake however long it is idle (#3928). The backend
// that runs it owns the choice, and every idle rule there reads it.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";

export const KEEP_AWAKE_CAPABILITY = "agent_runtime.keep_awake.v1";
export const KEEP_AWAKE_SWITCHES = Object.freeze(["on", "off"]);

/** Whether the Agent stays awake; with `keepAwake`, sets it first. */
export async function requestKeepAwake({ backend, requestBackend, agentId, keepAwake }) {
  const refused = backendCapabilityUnsupported(backend, KEEP_AWAKE_CAPABILITY, "keep an idle Agent awake");
  if (refused) return { error: refused };
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: `agent_runtime.keep_awake.${keepAwake === undefined ? "get" : "set"}`,
    requiredCapabilities: [KEEP_AWAKE_CAPABILITY],
    body: { schemaVersion: 1, agentId, ...(keepAwake === undefined ? {} : { keepAwake }) },
  }, backend.transportOptions);
  const result = response.result;
  if (result?.schemaVersion !== 1 || result.agentId !== agentId || typeof result.keepAwake !== "boolean" ||
      (keepAwake !== undefined && result.keepAwake !== keepAwake)) {
    throw Object.assign(new Error("The backend did not say whether the Agent stays awake."), { code: "runs_response_invalid" });
  }
  return { keepAwake: result.keepAwake };
}

export const formatKeepAwake = (keepAwake, name) => keepAwake
  ? `${name}: keep awake on (it never rests, however long it is idle)`
  : `${name}: keep awake off (it rests when its backend rests idle agents)`;
