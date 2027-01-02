/** Asks a backend whether the provider's cloud can run a task (#4429). */
export const CHOOSE_PLACE = "agent_spawn.choose_place.v1";

export const PRIVATE_TASK = "agent_spawn.cloud_task_private.v1";

const DETAILS = {
  home_path: "a home folder path", email: "an email address", login: "a Dure login",
  private_host: "a private host", key: "a key or token", project_rule: "a project redaction match",
};

/** Every kind a client needs words for. */
export const PRIVATE_KINDS = Object.keys(DETAILS);

export function privateFinding({ kind, line }, index) {
  if (typeof kind === "string" && Object.hasOwn(DETAILS, kind) && Number.isSafeInteger(line) && line > 0) {
    const start = index === 0 ? "Line" : "line";
    return `${start} ${line}${index > 0 ? "" : " has"} ${DETAILS[kind]}`;
  }
}

/** Read only the public facts. An unfamiliar entry makes the whole list
 * unreliable, even if the client would have shown just the first few. */
export function privateFindings(value) {
  if (!Array.isArray(value) || value.length > 20) return [];
  const findings = [];
  for (const item of value) {
    if (!item || !privateFinding(item)) return [];
    findings.push({ kind: item.kind, line: item.line });
  }
  return findings;
}

/** Asks a backend whether the person chose the cloud for a project's tasks. */
export const CLOUD_CHOICE = "agent_spawn.cloud_choice.v1";

/** The place a backend chose, or undefined when this build can't read it. */
export function chosenPlace(result) {
  const destination = result?.schemaVersion === 1 ? result.destination : undefined;
  if (destination?.kind === "here") return typeof destination.why?.reason === "string" ? destination : undefined;
  return destination?.kind === "cloud" ? destination : undefined;
}

/** Reasons a start stays here that are no news where the person picked no
 * place: it is an ordinary start. The desktop and the phone share this rule. */
export const UNSAID = new Set(["not_chosen", "files", "picked", "backend", "unchecked"]);

/** What a repeated start is told when the cloud surely never had its task:
 * why, for which login, and the agent and the start that waited for it. */
export function refusedStart(destination) {
  const refused = destination?.kind === "cloud" ? destination.refused : undefined;
  return typeof refused?.code === "string" && typeof refused.agentId === "string" &&
    typeof refused.operationId === "string" ? refused : undefined;
}

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

/** The key of the start that goes on here instead: always the same one, so a
 * repeated start finds that agent and makes no other. One from a UUID stays a
 * UUID, since `made_by_new` (agent_start.rs) knows a person's start by that. */
export const hereKey = (idempotencyKey) => UUID.test(idempotencyKey)
  ? ((parseInt(idempotencyKey[0], 16) + 8) % 16).toString(16) + idempotencyKey.slice(1)
  : `${idempotencyKey}-here`;
