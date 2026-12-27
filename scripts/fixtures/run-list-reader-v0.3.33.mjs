import { randomUUID } from "node:crypto";

// How the CLI of Dure 0.3.33 reads agent_spawn.list, copied from that release
// (cli/lib/run-agent-selection.mjs) and never edited: a CLI and a backend
// update apart. It goes with the last backend test that asks what it does.

const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
const isDureDomainIdV1 = (value) => typeof value === "string" && DOMAIN_ID.test(value);

const RUN_LAUNCH_STATES = new Set(["applying", "ready_to_succeed", "inspect_before_retry", "retry_required",
  "prompt_delivery_uncertain", "succeeded", "failed", "manual_intervention_required"]);

export function validRunPage(value) {
  return value?.schemaVersion === 1 && Array.isArray(value.runs) && value.runs.length <= 64 &&
    (value.nextCursor === null || isDureDomainIdV1(value.nextCursor)) &&
    value.runs.every((run) => [run.agentId, run.operationId, run.name, run.providerId, run.workspaceId, run.projectId]
      .every(isDureDomainIdV1) && RUN_LAUNCH_STATES.has(run.launchState) &&
      Number.isSafeInteger(run.createdAtMs) && run.createdAtMs >= 0 &&
      Number.isSafeInteger(run.updatedAtMs) && run.updatedAtMs >= run.createdAtMs &&
      (run.givenName === undefined || typeof run.givenName === "string")) &&
    value.runs.every((run, i) => i === 0 || run.operationId > value.runs[i - 1].operationId) &&
    (value.nextCursor === null || (value.runs.length === 64 && value.nextCursor === value.runs.at(-1).operationId));
}

export async function listRunRecords({ backend, requestBackend, selector, cursor }) {
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(), operation: "agent_spawn.list", requiredCapabilities: ["agent_spawn.list"],
    body: { schemaVersion: 1, ...(cursor ? { after: cursor } : {}), ...(selector ? { selector } : {}) },
  }, backend.transportOptions);
  const page = response.result;
  if (!validRunPage(page) || (selector && page.runs.some((entry) =>
      ![entry.name, entry.agentId, entry.operationId].includes(selector))) ||
      (cursor && page.runs.some((entry) => entry.operationId <= cursor))) {
    return { error: { code: "runs_response_invalid" } };
  }
  return { page, backend: response.backend };
}
