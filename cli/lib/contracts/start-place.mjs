/** Asks a backend whether the provider's cloud can run a task (#4429). */
export const CHOOSE_PLACE = "agent_spawn.choose_place.v1";

/** The place a backend chose, or undefined when this build can't read it. */
export function chosenPlace(result) {
  const destination = result?.schemaVersion === 1 ? result.destination : undefined;
  if (destination?.kind === "here") return typeof destination.why?.reason === "string" ? destination : undefined;
  return destination?.kind === "cloud" ? destination : undefined;
}

/** What a repeated start is told when the cloud surely never had its task:
 * why, for which login, and the agent and the start that waited for it. */
export function refusedStart(destination) {
  const refused = destination?.kind === "cloud" ? destination.refused : undefined;
  return typeof refused?.code === "string" && typeof refused.agentId === "string" &&
    typeof refused.operationId === "string" ? refused : undefined;
}

/** The key of the start that goes on here instead: always the same one, so a
 * repeated start finds that agent and makes no other. */
export const hereKey = (idempotencyKey) => `${idempotencyKey}-here`;
