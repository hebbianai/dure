/**
 * `dure profiles messages <ID> [on [--scope any] | off]` (#1799): the
 * person's consent that agents on the backend a profile reaches may leave
 * messages for agents on this computer. This computer's backend keeps the
 * consent (`client_link.v1`). Nothing reads a remote backend's messages yet;
 * what does will read them only while the consent holds.
 *
 * The backend asks the person itself. On a Mac whose screen this account is
 * logged in at, it shows the system's prompt (Touch ID or the account
 * password), naming the server and the agents it opens up, whoever ran this
 * command; there an agent can't give it. Elsewhere a person gives it here,
 * at an interactive terminal outside any agent, by typing the host. An
 * agent that talks to the backend itself can send the host too, so that
 * only slows a hijacked local agent down. Anyone may withdraw it.
 *
 * Neither stops code running as the same user that writes Dure's files.
 */
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";

export const CLIENT_LINK_CAPABILITY = "client_link.v1";

export const PROFILE_MESSAGES_HELP = `dure profiles messages <ID>                     Show your consent to messages from agents on that backend
dure profiles messages <ID> on [--scope any]    Give it
dure profiles messages <ID> off                 Withdraw it

Records your consent that agents on the backend profile <ID> reaches may leave
messages for agents on this computer: by default only for the agents this
computer introduced to that backend, with --scope any for any of yours. This
computer's backend keeps the consent, and it holds only while the profile
points at the same host, port and user and pins the same host key. Nothing
reads a remote backend's messages yet, so no message arrives because of it.
On a Mac where you are logged in at the screen, this computer's backend asks
you itself, at the system's prompt (Touch ID or your password), naming the
server's host, port and user and which of your agents it opens up; there an
agent can't give consent. Elsewhere, give it here in an interactive terminal
outside any agent, by typing the host. An agent that talks to the backend
itself can send the host too, so that only slows a hijacked local agent down.
Anyone may withdraw consent. Neither way stops a program running as you that
changes Dure's own files.`;

function refusal(message, code) {
  return Object.assign(new Error(message), { code });
}

function remoteCode(error) {
  return error instanceof BackendTransportError ? backendTransportErrorReport(error).error.remoteCode : undefined;
}

/** `[ID, action, --scope any]` from what follows `messages`. */
export function parseProfileMessagesArgs(rest) {
  const [profileId, ...others] = rest;
  const scopeAt = others.indexOf("--scope");
  const scope = scopeAt < 0 ? "introduced" : others[scopeAt + 1];
  const words = others.filter((_, index) => scopeAt < 0 || (index !== scopeAt && index !== scopeAt + 1));
  if (!profileId || words.length > 1 || !["on", "off", undefined].includes(words[0]) ||
    !["introduced", "any"].includes(scope) || (scopeAt >= 0 && words[0] !== "on")) {
    throw refusal(`Usage:\n${PROFILE_MESSAGES_HELP}`, "profile_messages_usage");
  }
  return { profileId, action: words[0] ?? "show", scope };
}

async function call(backend, request, operation, body) {
  const capabilities = backend?.profile?.expected?.capabilities ?? [];
  if (backend?.error) throw backend.error;
  if (!capabilities.includes(CLIENT_LINK_CAPABILITY)) {
    throw refusal("This computer's backend can't keep this consent. Update Dure on this computer.", "profile_messages_unsupported");
  }
  const response = await request(backend.profile, { operation, body, requiredCapabilities: [CLIENT_LINK_CAPABILITY] },
    backend.transportOptions);
  return response.result;
}

/** Which of this computer's agents a consent is for. */
function reachOf(scope) {
  return scope === "any" ? "any of your agents" : "the agents this computer introduced to it";
}

const NOTHING_READS = "Nothing reads that backend's messages yet.";

function describe(profileId, entry) {
  if (!entry) return `No consent to messages from agents on ${profileId}.\n`;
  const { consent, holds } = entry;
  const given = `${consent.grantedVia === "presence" ? "this Mac's prompt" : "a terminal"} on ${new Date(consent.grantedAtMs).toISOString()}`;
  return holds
    ? `Consent to messages from agents on ${profileId} for ${reachOf(consent.scope)}, given at ${given}. ${NOTHING_READS}\n`
    : `Consent to messages from agents on ${profileId} for ${reachOf(consent.scope)} was given at ${given}, but no ` +
      "longer holds: the profile now points elsewhere or pins another host key, or it was given at a terminal and " +
      `this Mac takes consent only at its prompt. Give it again with dure profiles messages ${profileId} on.\n`;
}

/** What the backend's refusal to take consent means here, by its code. */
const PUT_REFUSALS = {
  client_link_consent_declined: ["profile_messages_declined", "You didn't confirm on this Mac's prompt. Nothing was changed."],
  client_link_consent_busy: ["profile_messages_busy",
    "This Mac's prompt is already open for another consent. Cancel it unless you started it, then try again. Nothing was changed."],
  client_link_consent_paused: ["profile_messages_paused",
    "This Mac's prompt was just declined or left unanswered. Try again in half a minute. Nothing was changed."],
  client_link_consent_unavailable: ["profile_messages_unavailable",
    "This Mac can't show its confirmation prompt now; it may have no password set. Nothing was changed."],
  client_link_consent_host_mismatch: ["profile_messages_host_mismatch",
    "That isn't the host the profile points at. Nothing was changed."],
};

/** The host, as a person at an interactive terminal outside any agent typed it. */
async function typedHost(profileId, reach, { profiles, environment, isTty, readLine }) {
  if (callerClaim(environment)) {
    throw refusal("Consent is given by a person, not from inside an agent. Nothing was changed.", "profile_messages_inside_agent");
  }
  if (!isTty) {
    throw refusal("Giving consent asks you to type the host, so it runs in an interactive terminal. Nothing was changed.", "profile_messages_not_interactive");
  }
  const profile = profiles.find((candidate) => candidate.id === profileId);
  const host = profile?.transport?.kind === "ssh" ? profile.transport.host : undefined;
  if (!host) {
    throw refusal(`No SSH backend profile named ${profileId}. List them with dure profiles list. Nothing was changed.`, "profile_messages_not_remote");
  }
  const typed = (await readLine(
    `This consents to messages from agents on ${host}, and from anyone who can run as ` +
    `${profile.transport.user} there, for ${reach}. Type the host (${host}) to give it: `)).trim();
  if (typed !== host) {
    throw refusal("That isn't the host. Nothing was changed.", "profile_messages_host_mismatch");
  }
  return typed;
}

/** Runs one `dure profiles messages` command; resolves to the exit code. */
export async function runProfileMessages(rest, {
  backend, profiles, environment = process.env, isTty = Boolean(process.stdin.isTTY && process.stdout.isTTY),
  readLine, stdout = (text) => process.stdout.write(text),
  request = performBackendProfileRequest,
}) {
  const { profileId, action, scope } = parseProfileMessagesArgs(rest);
  if (action === "off") {
    await call(backend, request, "client_link.consent.remove", { schemaVersion: 1, profileId });
    stdout(`No consent to messages from agents on ${profileId}.\n`);
    return 0;
  }
  if (action === "show") {
    const { consents } = await call(backend, request, "client_link.consents", { schemaVersion: 1 });
    stdout(describe(profileId, consents.find((entry) => entry.consent.profileId === profileId)));
    return 0;
  }
  const reach = reachOf(scope);
  const { asks } = await call(backend, request, "client_link.consents", { schemaVersion: 1 });
  const body = { schemaVersion: 1, profileId, scope };
  if (asks === "presence") {
    stdout("Confirm on this Mac's prompt, which names the server. Nothing changes until you do.\n");
  } else {
    body.typedHost = await typedHost(profileId, reach, { profiles, environment, isTty, readLine });
  }
  try {
    await call(backend, request, "client_link.consent.put", body);
  } catch (error) {
    const refused = PUT_REFUSALS[remoteCode(error)];
    if (refused) throw refusal(refused[1], refused[0]);
    throw error;
  }
  stdout(`Consent to messages from agents on ${profileId} for ${reach} is recorded. ${NOTHING_READS}\n`);
  return 0;
}
