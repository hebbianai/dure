import { onThisComputer } from "./recovery-accounts.mjs";

const LIST_OPERATION = "provider_credential_profile.servers.list";
const CAPABILITY = "provider_credential_profile.servers.v1";
const SHOWN = 20;
/** The switch waits no longer than this for a line it can do without. */
const DEADLINE_MS = 2500;

/** The names of the MCP servers a person added in the account a switch leaves
 * and the next one lacks (#2557). `to` is absent for the default account. Only
 * this computer's backend is asked. The switch neither fails nor changes over
 * it: without an answer nothing is said. Copying one is for a person in the
 * app, who sees what it holds; the CLI has no command for it. */
export async function serversStaying({ providerId, from, to, backend, requestBackend }) {
  const { profile } = backend;
  if (!from || from === to || !onThisComputer(profile) || !profile.expected?.capabilities?.includes(CAPABILITY)) {
    return undefined;
  }
  try {
    const { result } = await requestBackend(profile, {
      operation: LIST_OPERATION, requiredCapabilities: [CAPABILITY],
      body: { schemaVersion: 1, providerId, fromCredentialId: from, ...(to ? { toCredentialId: to } : {}) },
    }, { ...backend.transportOptions, deadlineMs: DEADLINE_MS });
    const names = result?.servers?.map((server) => server?.name);
    return names?.length && names.every((name) => typeof name === "string") ? names : undefined;
  } catch {
    return undefined;
  }
}

/** A name is somebody's text: a character that draws nothing, breaks the line
 * or moves others is shown by its code. */
const shown = (name) => name.replace(/(?! )[\p{C}\p{Z}]/gu, (character) =>
  `<U+${character.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}>`);

export function serversStayingLine({ account, names }) {
  const rest = names.length - SHOWN;
  return `Servers that stay on ${shown(account)}: ${names.slice(0, SHOWN).map(shown).join(", ")}` +
    (rest > 0 ? ` and ${rest} more` : "");
}
