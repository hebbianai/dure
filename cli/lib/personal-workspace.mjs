/**
 * Shared helpers for `team.personal_query` and `team.personal_command`
 * against this host's personal workspace (`team.v1`). Used by `dure notify`
 * question withdrawal and verifiable message quotes (#5695).
 */

import { TEAM_CAPABILITY } from "./workspace-features.mjs";

/** The most pages of an agent's direct messages read to find the one with its person. */
const MOST_PAGES = 40;

/** What the backend's personal-workspace answer came to: what was done, or a refusal. */
export function decided(result) {
  if (result?.refused) {
    return { refused: { code: result.refused.refused, why: result.refused.why } };
  }
  if (result?.refusedAtHome) return { refused: { code: result.refusedAtHome, atHome: true } };
  return { done: result?.answer?.with ?? result?.reply };
}

/** Calls one personal-workspace operation on `backend`, attaching `sender` when present. */
export async function sendPersonalWorkspace({
  backend,
  requestBackend,
  operation,
  field,
  value,
  sender,
}) {
  const response = await requestBackend(
    backend.profile,
    {
      operation,
      body: { schemaVersion: 1, [field]: value, ...(sender ? { agent: sender } : {}) },
      requiredCapabilities: [TEAM_CAPABILITY],
    },
    backend.transportOptions,
  );
  return response.result;
}

/** The agent's direct messages, newest first, page by page, up to the one with its person. */
export async function personsConversation(send) {
  let after;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const listed = decided(await send("team.personal_query", "query", {
      read: "recent", kinds: ["dm"], limit: 50, ...(after ? { after } : {}),
    }));
    if (listed.refused) return listed;
    const own = (listed.done?.items ?? []).find((item) =>
      item.kind === "dm" && item.with?.length === 1 && item.with[0].kind === "person");
    if (own) return { conversation: own.conversation };
    after = listed.done?.next;
    if (!after) return {};
  }
  return {};
}
