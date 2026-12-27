/** Asks a backend whether the provider's cloud can run a task (#4429). */
export const CHOOSE_PLACE = "agent_spawn.choose_place.v1";

/** The place a backend chose, or undefined when this build can't read it. */
export function chosenPlace(result) {
  const destination = result?.schemaVersion === 1 ? result.destination : undefined;
  if (destination?.kind === "here") return typeof destination.why?.reason === "string" ? destination : undefined;
  return destination?.kind === "cloud" ? destination : undefined;
}
