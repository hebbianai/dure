import { validCloudEnvironment } from "./agent-spawn-worktree.mjs";

export const CLOUD_ENVIRONMENTS = "agent_spawn.cloud_environments.v1";

export function validEnvironmentName(name) {
  return typeof name === "string" && name.trim() === name && name.length > 0 && name.length <= 256 &&
    !/[\p{Cc}\p{Cf}]/u.test(name) && !name.includes("://");
}

/** Absent catalog means offline or an older backend. Only a successful
 * catalog can tell us a previously used configuration is no longer listed. */
export function cloudChoices(provider, result) {
  const valid = (id) => validCloudEnvironment(provider, id);
  if (result?.schemaVersion !== 1) return { recent: [] };
  const recent = Array.isArray(result.environments)
    ? result.environments.slice(0, 10).filter((entry) =>
      valid(entry?.id) && typeof entry.project === "string" && Number.isSafeInteger(entry.at) &&
      Number.isFinite(new Date(entry.at).getTime()))
    : [];
  const catalog = Array.isArray(result.catalog)
    ? result.catalog.filter((entry) => valid(entry?.id) && validEnvironmentName(entry.name))
    : undefined;
  const lastUsed = valid(result.lastUsed) &&
    (!catalog || catalog.some(({ id }) => id === result.lastUsed)) ? result.lastUsed : undefined;
  return { recent, catalog, lastUsed };
}
