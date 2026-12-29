/**
 * `dure profiles messages <ID> [on [--scope any] | off]` (#1799): the
 * person's consent that agents on the backend a profile reaches may leave
 * messages for agents on this computer. This computer's backend keeps the
 * consent (`client_link.v1`), and while it holds keeps a link to that
 * backend that reads the messages left there and delivers each into the
 * inbox of the agent it names, as untrusted text that answers and approves
 * nothing.
 *
 * The backend asks the person itself. On macOS it always shows the system's
 * prompt (Touch ID or the account password), naming the server, the agents
 * it opens up and a code the backend chose for that one prompt, whoever ran
 * the command. This command shows the code only once the prompt is showing.
 * There an agent can't give consent through Dure's API or CLI, and with
 * nobody at the screen nobody can. On Linux and Windows a person
 * gives it here, at an interactive terminal outside any agent, by typing the
 * host. An agent that talks to the backend itself can send the host too, so
 * that only slows a hijacked local agent down. Anyone may withdraw it.
 *
 * Neither stops code running as the same user that rewrites Dure's own
 * files, reads its key file, or replaces its keychain item.
 */
import { createInterface } from "node:readline/promises";
import { ageText } from "./age-text.mjs";
import { appBackendContext } from "./backend-query-context.mjs";
import { loadBackendProfiles } from "./backend-profiles.mjs";
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { formatSubcommandHelp } from "./command-help.mjs";
import { PROFILES_COMMANDS } from "./profiles-commands-help.mjs";
import { nameOrShortId, shortId } from "./short-id.mjs";

export const CLIENT_LINK_CAPABILITY = "client_link.v1";

/** The refusal of arguments `messages` doesn't take: its help. */
const usageRefusal = () =>
  refusal(formatSubcommandHelp(PROFILES_COMMANDS, "messages"), "profile_messages_usage");

function refusal(message, code) {
  return Object.assign(new Error(message), { code });
}

function remoteCode(error) {
  return error instanceof BackendTransportError ? backendTransportErrorReport(error).error.remoteCode : undefined;
}

/** `[ID, action, --scope any]` from what follows `messages`; `--reset` alone
 * is the repair, for every profile at once. */
export function parseProfileMessagesArgs(rest) {
  if (rest[0] === "--reset") {
    if (rest.length > 1) throw usageRefusal();
    return { action: "reset" };
  }
  const [profileId, ...others] = rest;
  if (others[0] === "relay") {
    const [, relayTo, action, ...extra] = others;
    if (!profileId || !relayTo || relayTo.startsWith("-") || relayTo === profileId || extra.length > 0 ||
      !["on", "off", undefined].includes(action)) {
      throw usageRefusal();
    }
    return { profileId, action: action ?? "show", relayTo };
  }
  const scopeAt = others.indexOf("--scope");
  const scope = scopeAt < 0 ? "introduced" : others[scopeAt + 1];
  if (scope === undefined) throw refusal("--scope takes introduced or any.", "profile_messages_usage");
  const words = others.filter((_, index) => scopeAt < 0 || (index !== scopeAt && index !== scopeAt + 1));
  if (!profileId || words.length > 1 || !["on", "off", undefined].includes(words[0]) ||
    !["introduced", "any"].includes(scope) || (scopeAt >= 0 && words[0] !== "on")) {
    throw usageRefusal();
  }
  return { profileId, action: words[0] ?? "show", scope };
}

/** What each of the backend's refusals means here, by its code. */
/** What to do about a record of removed profiles this computer's backend
 * can't read. */
const RESET_NEXT = "Run dure profiles messages --reset to drop every consent and relay and start that record again";

const REFUSALS = {
  client_link_removals_unreadable: () => ["profile_messages_removals_unreadable",
    `This computer's backend can't read its record of removed backend profiles, so no consent holds. ${RESET_NEXT}. ` +
    "Nothing was changed."],
  client_link_removals_unwritable: () => ["profile_messages_removals_unwritable",
    "This computer's backend changed the consents but couldn't update its record of removed backend profiles " +
    "beside its profile catalog: consents for profiles removed since don't hold until it can. Check that " +
    "folder's permissions."],
  client_link_consent_declined: () => ["profile_messages_declined",
    "You didn't confirm on this Mac's prompt. Nothing was changed."],
  client_link_consent_busy: () => ["profile_messages_busy",
    "This Mac's prompt is already open for another request. Nothing was changed."],
  client_link_consent_paused: () => ["profile_messages_paused",
    "This Mac's prompt was shown too recently. Each refusal in a row doubles the wait, up to 10 minutes. " +
    "Try again later. Nothing was changed."],
  client_link_consent_unavailable: () => ["profile_messages_unavailable",
    "This Mac can't show its confirmation prompt now: nobody may be logged in at its screen, or it has no " +
    "password set. Nothing was changed."],
  client_link_consent_host_mismatch: () => ["profile_messages_host_mismatch",
    "That isn't the host the profile points at. Nothing was changed."],
  client_link_consent_same_backend: (profileId, { throughProfileId: through }) => ["profile_messages_same_backend",
    `Messages from the backend ${profileId} reaches are on through ${through ?? "another of its profiles"}. Turn them ` +
    `off there first: dure profiles messages ${through ?? "<ID>"} off. Nothing was changed.`],
  client_link_profile_not_remote: (profileId) => ["profile_messages_not_remote",
    `${profileId} isn't a backend reached over SSH. Nothing was changed.`],
  client_link_profile_unavailable: (profileId) => ["profile_messages_profile_unavailable",
    `This computer's backend can't read a usable profile named ${profileId}. List them with dure profiles list. ` +
    "Nothing was changed."],
  client_link_request_invalid: () => ["profile_messages_request_invalid",
    "This computer's backend refused the request as malformed. Update Dure on this computer. Nothing was changed."],
  client_link_key_unavailable: () => ["profile_messages_key_unavailable",
    "This computer's backend can't read or keep the key it seals consent with. Nothing was changed."],
  client_link_consents_dropped: () => ["profile_messages_consents_dropped",
    "This computer's backend replaced its consent key and couldn't keep the consents under the new one: " +
    "your consents no longer hold. Give them again."],
  client_link_store_failed: () => ["profile_messages_store_failed",
    "This computer's backend couldn't read or record the consent. Nothing was changed."],
  client_link_relay_needs_consents: (profileId) => ["profile_messages_relay_needs_consents",
    `A relay holds only while messages from both backends are on: turn them on for ${profileId} first. ` +
    "Nothing was changed."],
  client_link_relay_same_backend: () => ["profile_messages_relay_same_backend",
    "Those two profiles reach one backend, or two copies of one backend's home: a relay goes from one " +
    "backend to another. Nothing was changed."],
  client_link_relay_words_too_long: () => ["profile_messages_relay_words_too_long",
    "The two servers' and profiles' names are too long for this Mac's prompt to show whole; shorter profile " +
    "names may fit. Nothing was changed."],
};

async function call(backend, request, operation, body) {
  const capabilities = backend?.profile?.expected?.capabilities ?? [];
  if (backend?.error) throw backend.error;
  if (!capabilities.includes(CLIENT_LINK_CAPABILITY)) {
    throw refusal("This computer's backend can't keep this consent. Update Dure on this computer.", "profile_messages_unsupported");
  }
  try {
    const response = await request(backend.profile, { operation, body, requiredCapabilities: [CLIENT_LINK_CAPABILITY] },
      backend.transportOptions);
    return response.result;
  } catch (error) {
    const code = remoteCode(error);
    if (!code) throw error;
    const named = body.profileId ?? `${body.fromProfileId} and ${body.toProfileId}`;
    const [refused, message] = REFUSALS[code]?.(named, error.details) ??
      ["profile_messages_refused", `This computer's backend refused it (${code}). Nothing was changed.`];
    throw refusal(message, refused);
  }
}

const NO_PROMPT = "No prompt was opened by this command; cancel any prompt on this Mac's screen.";

/** A failure before this command's prompt showed: says no prompt is its own. */
function beforeAnyPrompt(error) {
  const message = error instanceof Error ? error.message : String(error);
  return Object.assign(new Error(`${message} ${NO_PROMPT}`), { code: error?.code ?? "profile_messages_refused" });
}

/** The answers after which nothing can have changed. */
const KNOWN_ENDINGS = new Set(["profile_messages_declined", "profile_messages_unavailable", "profile_messages_store_failed",
  "profile_messages_key_unavailable", "profile_messages_consents_dropped", "profile_messages_removals_unreadable"]);

/** A failure after this command showed its prompt's code: unless the backend
 * said how the prompt ended, the prompt may still be open. */
function afterThePrompt(error, code, profileId) {
  if (KNOWN_ENDINGS.has(error?.code)) return error;
  return refusal(`The prompt with code ${code} may still be open: confirming it records the consent, and ` +
    `cancelling it changes nothing. See the result with dure profiles messages ${profileId}.`,
  "profile_messages_outcome_unknown");
}

/** Has the backend show its prompt; the code and the ask once it is showing. */
async function askAtThePrompt(backend, request, operation, body) {
  let asked;
  try {
    asked = await call(backend, request, operation, body);
  } catch (error) {
    // A prompt the person or the system declined at once did show, briefly.
    if (error?.code === "profile_messages_declined") {
      throw refusal("This Mac's prompt closed at once without a pass. Nothing was changed.", error.code);
    }
    throw beforeAnyPrompt(error);
  }
  if (!/^\d{4}$/.test(asked?.code ?? "") || typeof asked?.askId !== "string") {
    throw beforeAnyPrompt(refusal("This computer's backend answered with something this command can't read.",
      "profile_messages_request_invalid"));
  }
  return asked;
}

/** Which of this computer's agents a consent is for. */
function reachOf(scope) {
  return scope === "any" ? "any of your agents" : "the agents this computer introduced to it";
}

const DELIVERED_AS = "Its messages reach the agents they name as untrusted text, which answers and approves nothing.";

/** What a consent's link is doing, in this computer's words. */
const LINK_FAILURES = {
  unsupported: "that backend can't keep messages for this computer; update Dure there, then add the profile again",
  refused: "that backend refused this computer's reads",
  unreachable: "that backend couldn't be reached",
  malformed: "that backend answered with something this computer won't read",
  stale: "that backend didn't match its profile; if it was updated since the profile was added, add the profile again",
  moved: "the profile points elsewhere than the consent was given for",
  local: "this computer couldn't keep what the link needs",
};

function describeLink(link) {
  if (!link) return "Not linked yet.";
  const why = LINK_FAILURES[link.lastFailure] ?? "it failed";
  if (link.phase === "parked") {
    if (link.loginDenied === true) {
      return "Not linked: that server accepted none of this computer's SSH keys. It tries again within an hour, or at once when a key or this Host changes.";
    }
    return `Not linked: ${why}. It tries again in a few minutes, or when a consent changes.`;
  }
  if (link.phase === "retrying") {
    return `Not linked now: ${why} (${link.failuresInARow} in a row). It tries again by itself.`;
  }
  if (link.phase !== "reading" || link.lastReadAtMs === null || link.lastReadAtMs === undefined) {
    return "Linking to that backend.";
  }
  return `Linked: last read ${new Date(link.lastReadAtMs).toISOString()}; since the link began, ` +
    `${count(link.delivered, "message")} delivered, ${count(link.notDelivered, "message")} not ` +
    `(no agent it names here that this consent opens up), ${count(link.held, "waiting")}.${describeWaiting(link.waiting)}`;
}

/** The most agents one link's line names. */
const MAX_NAMED = 10;

/** Whom what a link holds is for and how long the oldest waits, the longest
 * wait first; nothing from a backend that doesn't say. */
function describeWaiting(waiting) {
  if (!Array.isArray(waiting) || waiting.length === 0) return "";
  const named = waiting.slice(0, MAX_NAMED).map(({ agentId, name, on, count: held, oldestSentAtMs }) =>
    `${agentId ? nameOrShortId(name ?? agentId, agentId) : shortId(name)}${on ? ` on ${on}` : ""} (${held}, the oldest sent ${ageText(oldestSentAtMs)} ago)`);
  const more = waiting.length - named.length;
  return ` Waiting for ${named.join(", ")}${more > 0 ? ` and ${more} more` : ""}.`;
}

function count(n, noun) {
  const number = Number.isSafeInteger(n) && n >= 0 ? n : 0;
  return noun === "waiting" ? `${number} waiting` : `${number} ${noun}${number === 1 ? "" : "s"}`;
}

/** Why a consent no longer holds, as the backend says it. */
const LAPSES = {
  moved: "the profile now points elsewhere or pins another host key",
  terminal: "it was given at a terminal, and this Mac takes consent only at its prompt",
  unconfirmed: "this computer's backend can't confirm it gave it",
  removals_unreadable: "this computer's backend can't read its record of removed backend profiles, so no consent holds",
};

/** The other profiles of the backend `profileId` reaches, as the consents that
 * hold say. */
function othersOfTheBackend(profileId, consents) {
  const all = consents.filter((entry) => entry.holds).map((entry) => [entry.consent.profileId, ...entry.alsoFor ?? []]);
  return [...new Set(all.filter((ids) => ids.includes(profileId)).flat())].filter((id) => id !== profileId);
}

/** The consents of other profiles of the backend `profileId` reaches that
 * hold, and so hold for it too. */
function holdingThrough(profileId, consents) {
  return consents.filter((entry) => entry.holds && entry.alsoFor?.includes(profileId));
}

/** Whether `consents`, as this computer's backend lists them
 * (`client_link.consents`), let agents on the backend `profileId` reaches
 * message this computer's agents now: its own consent holds, or another
 * profile's of that backend does. */
export function messagesOn(profileId, consents) {
  return consents.some((entry) => entry.holds && entry.consent?.profileId === profileId) ||
    holdingThrough(profileId, consents).length > 0;
}

/** What the consents say of the backend `profileId` reaches: its own, and
 * those that other profiles of that backend have, which are for it too. */
function describeBackend(profileId, consents, keyUsable) {
  const own = consents.find((entry) => entry.consent.profileId === profileId);
  const through = holdingThrough(profileId, consents);
  const ids = through.map((entry) => entry.consent.profileId);
  const others = othersOfTheBackend(profileId, consents);
  const together = others.length === 0
    ? ""
    : `Turning them off on ${profileId} also turns them off on ${others.join(" and ")}, which ` +
      `${others.length === 1 ? "reaches" : "reach"} the same backend.\n`;
  return own?.holds || through.length === 0
    ? describe(profileId, own, keyUsable) + together
    : `Messages from agents on ${profileId} are on through ${ids.join(" and ")}.\n${together}` +
      through.map((entry) => describe(entry.consent.profileId, entry, keyUsable)).join("");
}

function describe(profileId, entry, keyUsable) {
  if (!entry) return `No consent to messages from agents on ${profileId}.\n`;
  const { consent, holds } = entry;
  const given = `${consent.grantedVia === "presence" ? "this Mac's prompt" : "a terminal"} on ${new Date(consent.grantedAtMs).toISOString()}`;
  const why = keyUsable === false
    ? "this computer's backend has no consent key it can use now, so no consent holds"
    : LAPSES[entry.lapsed] ?? "the profile now points elsewhere or pins another host key, it was given at a " +
      "terminal and this Mac takes consent only at its prompt, or this computer's backend can't confirm it gave it";
  return holds
    ? `Consent to messages from agents on ${profileId} for ${reachOf(consent.scope)}, given at ${given}. ` +
      `${describeLink(entry.link)} ${DELIVERED_AS}\n`
    : `Consent to messages from agents on ${profileId} for ${reachOf(consent.scope)} was given at ${given}, but no ` +
      `longer holds: ${why}. ` +
      (keyUsable !== false && entry.lapsed === "removals_unreadable"
        ? `${RESET_NEXT}, then give it again.\n`
        : `Give it again with dure profiles messages ${profileId} on.\n`);
}

/** The host of `profileId`, as a person at an interactive terminal outside
 * any agent typed it after the question `questionOf` asks of its SSH transport. */
async function typedHost(profileId, questionOf, { profiles, environment, isTty, readLine }) {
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
  const typed = (await readLine(questionOf(profile.transport))).trim();
  if (typed !== host) {
    throw refusal("That isn't the host. Nothing was changed.", "profile_messages_host_mismatch");
  }
  return typed;
}

/** Runs one `dure profiles messages` command; resolves to the exit code. */
export async function runProfileMessages(rest, {
  backend, profiles, environment = process.env, isTty = Boolean(process.stdin.isTTY && process.stdout.isTTY),
  readLine, stdout = (text) => process.stdout.write(text),
  request = performBackendProfileRequest, platform = process.platform,
}) {
  const parsed = parseProfileMessagesArgs(rest);
  if (parsed.action === "reset") {
    const { removed } = await call(backend, request, "client_link.consents.reset", { schemaVersion: 1 });
    stdout((removed
      ? "Every consent to messages and every relay is dropped, and the record of removed backend profiles starts " +
        "again. Give each one again with dure profiles messages <ID> on.\n"
      : "No consent to messages or relay was kept. The record of removed backend profiles starts again.\n") +
      "This computer also forgot which of its agents were introduced to each backend: consent for those alone " +
      "reaches an agent again once it starts a Run or sends a message there.\n");
    return 0;
  }
  if (parsed.relayTo !== undefined) {
    return runRelay(parsed, { backend, profiles, environment, isTty, readLine, stdout, request, platform });
  }
  const { profileId, action, scope } = parsed;
  if (action === "off") {
    const { othersStopped, alsoFor = [] } =
      await call(backend, request, "client_link.consent.remove", { schemaVersion: 1, profileId });
    stdout(othersStopped
      ? "Withdrawn. Your other consents no longer hold; give them again once this computer's backend can read its " +
        "consent key.\n"
      : `No consent to messages from agents on ${profileId}` +
        `${alsoFor.length === 0 ? "" : `, nor on ${alsoFor.join(" and ")}: they are on or off together`}.\n`);
    return 0;
  }
  if (action === "show") {
    const { consents, keyUsable } = await call(backend, request, "client_link.consents", { schemaVersion: 1 });
    stdout(describeBackend(profileId, consents, keyUsable));
    return 0;
  }
  const reach = reachOf(scope);
  let asks;
  try {
    ({ asks } = await call(backend, request, "client_link.consents", { schemaVersion: 1 }));
  } catch (error) {
    // On a Mac this command would have asked at the prompt.
    throw platform === "darwin" ? beforeAnyPrompt(error) : error;
  }
  const body = { schemaVersion: 1, profileId, scope };
  let recorded;
  if (asks === "presence") {
    const { askId, code } = await askAtThePrompt(backend, request, "client_link.consent.ask",
      { schemaVersion: 1, profileId, scope });
    stdout(`This command's code: ${code}\n` +
      `Confirm this Mac's prompt only if it shows code ${code}, and cancel any other. ` +
      "Nothing changes until you confirm.\n");
    try {
      recorded = await call(backend, request, "client_link.consent.wait", { schemaVersion: 1, askId });
    } catch (error) {
      throw afterThePrompt(error, code, profileId);
    }
  } else {
    body.typedHost = await typedHost(profileId, (transport) =>
      `This consents to messages from agents on ${transport.host}, and from anyone who can run as ` +
      `${transport.user} there, for ${reach}. Type the host (${transport.host}) to give it: `,
    { profiles, environment, isTty, readLine });
    recorded = await call(backend, request, "client_link.consent.put", body);
  }
  stdout(`Consent to messages from agents on ${profileId} for ${reach} is recorded. ${DELIVERED_AS}\n` +
    (recorded?.othersDropped ? "Your other consents were dropped; give them again.\n" : ""));
  return 0;
}

const RELAYED_AS = "Each reaches the agent it names there as untrusted text, which answers and approves nothing.";

/** What the consent to relays from `from` to `to` is, in this computer's words. */
function describeRelay(from, to, entry, keyUsable) {
  const pair = `messages from agents on ${from} to agents on ${to} through this computer`;
  if (!entry) return `No consent to ${pair}.\n`;
  const { relay, holds } = entry;
  const given = `${relay.grantedVia === "presence" ? "this Mac's prompt" : "a terminal"} on ` +
    new Date(relay.grantedAtMs).toISOString();
  const why = keyUsable === false
    ? "this computer's backend has no consent key it can use now, so no consent holds"
    : "a profile points elsewhere or pins another host key, messages from one of the backends aren't on, it was " +
      "given at a terminal and this Mac takes consent only at its prompt, or this computer's backend can't confirm " +
      "it gave it";
  return holds
    ? `Consent to ${pair}, given at ${given}. ${RELAYED_AS}\n`
    : `Consent to ${pair} was given at ${given}, but no longer holds: ${why}. Give it again with dure profiles ` +
      `messages ${from} relay ${to} on.\n`;
}

/** `dure profiles messages <A> relay <B> [on|off]`: the consent to relays
 * from agents on A to agents on B through this computer. */
async function runRelay({ profileId: from, relayTo: to, action }, {
  backend, profiles, environment, isTty, readLine, stdout, request, platform,
}) {
  const pair = { schemaVersion: 1, fromProfileId: from, toProfileId: to };
  if (action === "off") {
    const { removed, othersStopped } = await call(backend, request, "client_link.relay.remove", pair);
    stdout(othersStopped
      ? "Withdrawn. Your other consents no longer hold; give them again once this computer's backend can read its " +
        "consent key.\n"
      : removed
        ? `Withdrawn: agents on ${from} no longer message agents on ${to} through this computer.\n`
        : `No consent to messages from agents on ${from} to agents on ${to} through this computer.\n`);
    return 0;
  }
  if (action === "show") {
    const { consents = [], relays = [], keyUsable } =
      await call(backend, request, "client_link.consents", { schemaVersion: 1 });
    const of = (profileId) => [profileId, ...othersOfTheBackend(profileId, consents)];
    // The one for these two profiles, or for others of the same two backends.
    const given = of(from).flatMap((source) => of(to).flatMap((target) => relays.filter((entry) =>
      entry.relay?.from?.profileId === source && entry.relay?.to?.profileId === target)));
    const found = given.find((entry) => entry.holds) ?? given[0];
    stdout(describeRelay(found?.relay.from.profileId ?? from, found?.relay.to.profileId ?? to, found, keyUsable));
    return 0;
  }
  let asks;
  let consents;
  try {
    ({ asks, consents = [] } = await call(backend, request, "client_link.consents", { schemaVersion: 1 }));
  } catch (error) {
    throw platform === "darwin" ? beforeAnyPrompt(error) : error;
  }
  // It is given for the profiles that messages are on through.
  const [source, target] = [from, to].map((profileId) =>
    (consents.find((entry) => entry.holds && entry.consent.profileId === profileId) ??
      consents.find((entry) => entry.holds && entry.alsoFor?.includes(profileId)))?.consent.profileId ?? profileId);
  if (source !== from || target !== to) {
    throw refusal(`Messages from these backends are on through ${source} and ${target}, so the relay is given for those: ` +
      `dure profiles messages ${source} relay ${target} on. Nothing was changed.`, "profile_messages_relay_other_profile");
  }
  let recorded;
  if (asks === "presence") {
    const { askId, code } = await askAtThePrompt(backend, request, "client_link.relay.ask", pair);
    stdout(`This command's code: ${code}\n` +
      `Confirm this Mac's prompt only if it shows code ${code}, and cancel any other. ` +
      "Nothing changes until you confirm.\n");
    try {
      recorded = await call(backend, request, "client_link.consent.wait", { schemaVersion: 1, askId });
    } catch (error) {
      throw afterThePrompt(error, code, `${from} relay ${to}`);
    }
  } else {
    const source = profiles.find((candidate) => candidate.id === from)?.transport;
    const typed = await typedHost(to, (transport) =>
      `This lets agents on ${source?.host ?? from}, and anyone who can run as ${source?.user ?? "its user"} there, ` +
      `message agents on ${transport.host} through this computer. Type the host of ${to} (${transport.host}) to ` +
      "give it: ",
    { profiles, environment, isTty, readLine });
    recorded = await call(backend, request, "client_link.relay.put", { ...pair, typedHost: typed });
  }
  stdout(`Consent to messages from agents on ${from} to agents on ${to} through this computer is recorded. ` +
    `${RELAYED_AS}\n` + (recorded?.othersDropped ? "Your other consents were dropped; give them again.\n" : ""));
  return 0;
}

/** One line a person types at this terminal. */
async function askAtTheTerminal(question) {
  const terminal = createInterface({ input: process.stdin, output: process.stdout });
  try {
    return await terminal.question(question);
  } finally {
    terminal.close();
  }
}

/** `dure profiles messages` as the CLI runs it: through this computer's own
 * backend, with this host's profile catalog and this terminal. Resolves to
 * the exit code. */
export async function runProfileMessagesCommand(rest, { fail }) {
  try {
    // Arguments it doesn't take are refused before any backend or profile is read.
    parseProfileMessagesArgs(rest);
    return await runProfileMessages(rest, {
      backend: await appBackendContext(),
      profiles: loadBackendProfiles().profiles,
      readLine: askAtTheTerminal,
    });
  } catch (error) {
    return fail(error instanceof Error ? error.message : String(error));
  }
}
