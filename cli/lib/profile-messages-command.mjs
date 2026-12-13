/**
 * `dure profiles messages <ID> [on [--scope any] | off]` (#1799): whether
 * agents on the backend a profile reaches may leave messages for agents on
 * this computer. This computer's backend keeps the consent
 * (`client_link.v1`) and reads that backend's messages only while it holds.
 *
 * The backend asks the person itself. On a Mac whose screen this account is
 * logged in at, it shows the system's prompt (Touch ID or the account
 * password), naming the server and the agents it opens up, whoever ran this
 * command; there an agent can't turn it on. Elsewhere a person turns it on
 * here, at an interactive terminal outside any agent, by typing the host.
 * An agent that talks to the backend itself can send the host too, so that
 * only slows a hijacked local agent down. Anyone may turn it off.
 *
 * Neither stops code running as the same user that writes Dure's files.
 */
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";

export const CLIENT_LINK_CAPABILITY = "client_link.v1";

export const PROFILE_MESSAGES_HELP = `dure profiles messages <ID>                     Show whether agents on that backend may message yours
dure profiles messages <ID> on [--scope any]    Let them
dure profiles messages <ID> off                 Stop them

Agents on the backend profile <ID> reaches may then leave messages for agents on
this computer, which this computer's backend reads over that profile and puts in
their inboxes, marked as untrusted. With the default scope only the agents this
computer introduced to that backend can be reached; --scope any lets them reach
any of yours. The consent holds only while the profile points at the same host,
port and user and pins the same host key.
On a Mac where you are logged in at the screen, this computer's backend asks
you itself, at the system's prompt (Touch ID or your password), naming the
server's host, port and user and which of your agents it opens up; there an
agent can't turn messages on. Elsewhere, turn them on here in an interactive
terminal outside any agent, by typing the host. An agent that talks to the
backend itself can send the host too, so that only slows a hijacked local
agent down. Anyone may turn messages off. Neither way stops a program running
as you that changes Dure's own files.`;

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

function describe(profileId, entry) {
  if (!entry) return `Agents on ${profileId} can't message your agents.\n`;
  const { consent, holds } = entry;
  const scope = consent.scope === "any" ? "any of your agents" : "the agents this computer introduced to it";
  const given = `${consent.grantedVia === "presence" ? "this Mac's prompt" : "a terminal"} on ${new Date(consent.grantedAtMs).toISOString()}`;
  return holds
    ? `Agents on ${profileId} may message ${scope}. Turned on at ${given}.\n`
    : `Agents on ${profileId} were allowed to message ${scope} (turned on at ${given}), but that no longer ` +
      "holds: the profile now points elsewhere or pins another host key, or it was turned on at a terminal and " +
      "this Mac takes consent only at its prompt. Turn messages on again to allow it.\n";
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
    throw refusal("Messages are turned on by a person, not from inside an agent. Nothing was changed.", "profile_messages_inside_agent");
  }
  if (!isTty) {
    throw refusal("Turning messages on asks you to type the host, so it runs in an interactive terminal. Nothing was changed.", "profile_messages_not_interactive");
  }
  const profile = profiles.find((candidate) => candidate.id === profileId);
  const host = profile?.transport?.kind === "ssh" ? profile.transport.host : undefined;
  if (!host) {
    throw refusal(`No SSH backend profile named ${profileId}. List them with dure profiles list. Nothing was changed.`, "profile_messages_not_remote");
  }
  const typed = (await readLine(
    `Agents on ${host} will be able to leave messages for ${reach}. Anyone who can run as ` +
    `${profile.transport.user} there can, too. Type the host (${host}) to allow it: `)).trim();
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
    stdout(`Agents on ${profileId} can't message your agents.\n`);
    return 0;
  }
  if (action === "show") {
    const { consents } = await call(backend, request, "client_link.consents", { schemaVersion: 1 });
    stdout(describe(profileId, consents.find((entry) => entry.consent.profileId === profileId)));
    return 0;
  }
  const reach = scope === "any" ? "any of your agents" : "the agents this computer introduced to it";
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
  stdout(`Agents on ${profileId} may now message ${reach}.\n`);
  return 0;
}
