/**
 * What this host's backend does with the person's conversations, as its
 * `team.status` lists it (crates/dure-app/team/src/host/feature.rs). A
 * command asks before it sends what an older backend would refuse or not
 * understand.
 */
import { TEAM_CAPABILITY } from "./channel-command.mjs";

/** How long asking the backend may take. */
const STATUS_DEADLINE_MS = 3_000;

/** Whether the backend lists `feature`. Throws what the transport throws. */
export async function workspaceOffers(feature, { backend, requestBackend }) {
  if (!backend?.profile?.expected?.capabilities?.includes(TEAM_CAPABILITY)) return false;
  const status = await requestBackend(backend.profile, {
    operation: "team.status",
    body: { schemaVersion: 1 },
    requiredCapabilities: [TEAM_CAPABILITY],
  }, { ...backend.transportOptions, deadlineMs: STATUS_DEADLINE_MS });
  const features = status?.result?.personal?.features;
  return Array.isArray(features) && features.includes(feature);
}
