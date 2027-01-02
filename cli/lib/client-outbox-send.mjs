/**
 * `dure send --to-client AGENT`: an agent on this backend leaves a message
 * for an agent on a computer that uses this backend (#1799). An agent that an
 * agent of a computer started here sends to that computer unless --client
 * names another, and `--to-client --parent` sends to that agent itself.
 * `--to-client --via PROFILE AGENT_ID` leaves it for the computer to relay to
 * the agent with that Agent ID on another backend it reaches by PROFILE; this
 * backend refuses it at send time once the computer's `accepts` list is known
 * to omit `relay`, and settles queued entries unsupported if one that doesn't
 * reads.
 *
 * The message goes into this backend's client outbox (`client_outbox.v1`).
 * The computer reads it over the backend profile it holds, delivers it to
 * its own agent's inbox and settles it. Nothing here reaches the computer,
 * and the computer writes nothing to a terminal. The backend names the
 * sending agent itself, from the Agent or Session this process runs as.
 *
 * `dure send --to-client --status ENTRY` reads what became of one message, and
 * the receipt of a send says how many wait for that agent (#4288). Both come
 * from this backend's own outbox: the computer says nothing about its agents.
 */
import { parseWaitForRoom } from "./wait-duration.mjs";
export { parseWaitForRoom };
import { randomUUID } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";
import { ageText } from "./age-text.mjs";
import { toClientTimeline } from "./delivery-timeline.mjs";
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { inboxCommandRefusal, providerCommandName } from "./provider-command.mjs";
import { requireSendBackend } from "./send-backend-refusal.mjs";
import { NOT_SENT, OUTCOME_UNKNOWN, SendFailure, sendFailureOf } from "./send-failure.mjs";
import { beginsWith, idBeginning, shortForm, shortId, shortIds } from "./short-id.mjs";

export const CLIENT_OUTBOX_CAPABILITY = "client_outbox.v1";
// A computer that reads this backend's outbox finds the agent a message is
// for by the beginning of its Agent ID too, as an answer line names it
// (#2924; crates/dure-app/control-plane/src/client_link/deliver.rs).
export const CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY = "client_outbox.recipient_beginning.v1";
const MAX_TEXT_BYTES = 16 * 1024;
// An agent name or Agent ID on the computer: a plain token, as older backends
// require and as sender names stay (crates/dure-app/src/client_outbox.rs `agent_name`).
const AGENT = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,63}$/;
const MAX_RECIPIENT_NAME_CHARS = 128;
const MAX_RECIPIENT_NAME_BYTES = 256;
const RECIPIENT_FORBIDDEN = /[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}\u034f\u115f\u1160\u17b4\u17b5\u180b-\u180f\u2065\u2800\u3164\ufe00-\ufe0f\uffa0\ufff0-\ufffc\u{e0000}-\u{e0fff}]/u;

/** Whether `value` is a valid recipient name for `--to-client`: either a plain
 * token (`AGENT`) or a single-line plain-word name matching
 * `dure_app::client_outbox::recipient_name`. */
function validRecipientName(value) {
  if (typeof value !== "string") return false;
  if (AGENT.test(value)) return true;
  return value.length > 0 && value.trim() === value && !value.includes("  ") &&
    [...value].length <= MAX_RECIPIENT_NAME_CHARS &&
    Buffer.byteLength(value, "utf8") <= MAX_RECIPIENT_NAME_BYTES &&
    /^[\p{Alphabetic}\p{N}]/u.test(value) &&
    !/[^\S ]/u.test(value) &&
    !RECIPIENT_FORBIDDEN.test(value);
}
const CLIENT_ID = /^[a-z0-9-]{16,64}$/;
// A backend profile ID, as the computer's catalog spells it
// (crates/dure-app/protocol/src/backend_profile.rs).
const PROFILE = /^[a-z0-9](?:[a-z0-9._-]{0,62}[a-z0-9])?$/;
// An Agent ID, as every backend checks it
// (crates/dure-app/protocol/src/domain_id.rs).
const AGENT_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
// An Agent ID of a computer's agent, or its beginning, as an answer line
// names it: 6 or more of its hex characters, with or without `agent-`, as
// that computer's backend finds one (client_link/deliver.rs).
const AGENT_ID_BEGINNING = /^(?:agent-)?[0-9a-f]{6,32}$/;
// An Agent ID that backend finds by its beginning: `agent-` and a random part.
const GENERATED_AGENT_ID = /^agent-[0-9a-f]{16,}$/;
export const PARENT_PLACEMENT = "--parent goes right after --to-client, in place of the agent";
// `--wait-for-room DURATION`: positive whole seconds, minutes or hours, up to 2h.
const WAIT_FOR_ROOM_INTERVAL_MS = 30_000;

/** A send `--to-client` starts with it: `dure send --to-client AGENT
 * [--client ID] [--wait-for-room DURATION] <text...>`, `--to-client --parent`
 * for the agent of a computer that started this one, or `--to-client --via
 * PROFILE AGENT_ID` for an agent on another backend that computer reaches. Any
 * other send is left exactly as it was, so a message's own words may still say
 * `--client` or `--to-client`. `toClient` is `{ agent }`, `{ parent: true }` or
 * `{ relay: { profileId, agentId } }`, and undefined for an ordinary send. */
export function extractToClient(args) {
  if (args[0] !== "--to-client") return { toClient: undefined, clientId: undefined, remaining: args };
  const named = args[1];
  let toClient;
  let start = 2;
  if (named === "--via") {
    const [profileId, agentId] = args.slice(2, 4);
    if (!profileId || profileId.startsWith("-") || !agentId || agentId.startsWith("-")) {
      throw new Error("--to-client --via requires the computer's profile ID for the other backend and an Agent ID there");
    }
    toClient = { relay: { profileId, agentId } };
    start = 4;
  } else {
    if (!named || (named.startsWith("-") && named !== "--parent")) {
      throw new Error("--to-client requires an agent name or Agent ID, --parent, or --via PROFILE AGENT_ID");
    }
    toClient = named === "--parent" ? { parent: true } : { agent: named };
  }
  const remaining = [];
  let clientId;
  let waitForRoom;
  for (let index = start; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    // `--parent` names the recipient, so it goes nowhere but first: elsewhere
    // the shared parser would take the next word of the message as its value.
    if (argument === "--parent") throw new Error(PARENT_PLACEMENT);
    // So does `--via`: elsewhere it would be read as the message's words.
    if (argument === "--via") throw new Error("--via goes right after --to-client, in place of the agent");
    if (argument === "--client") {
      if (clientId !== undefined) throw new Error("Choose --client once");
      clientId = args[++index];
      if (!clientId || clientId.startsWith("-")) throw new Error("--client requires a computer ID");
      continue;
    }
    if (argument === "--wait-for-room") {
      if (waitForRoom !== undefined) throw new Error("Choose --wait-for-room once");
      const raw = args[++index];
      if (!raw || raw.startsWith("-")) {
        throw new Error("--wait-for-room requires a duration such as 30m or 2h, up to 2h.");
      }
      waitForRoom = parseWaitForRoom(raw);
      continue;
    }
    remaining.push(argument);
  }
  if (toClient.parent && clientId !== undefined) {
    throw new Error("--to-client --parent goes to the computer whose agent started this one, so it takes no --client");
  }
  return { toClient, clientId, ...(waitForRoom === undefined ? {} : { waitForRoom }), remaining };
}

const keepsMessagesForComputers = (backend) =>
  backend.profile.expected?.capabilities?.includes(CLIENT_OUTBOX_CAPABILITY) === true;

// A relay names the agent by its Agent ID on the other backend, which this
// backend can't know, and the computer's profile for it (#1799: names there
// aren't looked up). Only the person at the computer can allow it.
const RELAY_ROUTE = "use dure send --to-client --via <profile> " +
  "<agent-id>, with the computer's profile ID for that backend and the Agent ID there, once the person at the " +
  "computer allows it with dure profiles messages <this backend's profile> relay <profile> on.";

/** The sends that reach agent `name`, which `backend` has none by: one
 * sentence for an agent on a computer that uses this backend (falling back to
 * `<agent-id>` when `name` is not a valid recipient name), and one for an
 * agent on another backend that computer relays to. Null where both are
 * refused without asking the backend: outside an agent, or on a backend that
 * keeps no such messages. Whether a computer reads this backend now, the
 * commands themselves say. Whether it delivers or relays a message is settled
 * later in this backend's outbox, where dure send --to-client --status reads
 * it. */
export function toClientRoutes(name, { backend, environment = process.env }) {
  if (!(callerClaim(environment) && keepsMessagesForComputers(backend))) return null;
  const direct = validRecipientName(name)
    ? dureCommandLine(["send", "--to-client", name])
    : "dure send --to-client <agent-id>";
  return `If it runs on a computer that uses this backend, use ${direct} ` +
    `instead. If it runs on another backend that computer uses, ${RELAY_ROUTE}`;
}

/** The line that ends a message an agent of a computer that uses this
 * backend sends to an agent here: the send that answers it, built from the
 * computer's and its agent's IDs (`client`), as the computer's backend names
 * them (client-introduction.mjs). `short` when both sides read the beginning
 * of an Agent ID (#2924): the agent's short ID alone, which dure send there
 * leaves for the one computer that reads that backend
 * (sendToLinkedComputer). Undefined when --to-client couldn't take them. */
export function toClientAnswerLine({ agentId, clientId }, { short = false } = {}) {
  if (!AGENT.test(agentId ?? "") || !CLIENT_ID.test(clientId ?? "")) return undefined;
  return short && GENERATED_AGENT_ID.test(agentId)
    ? `Answer: \`${dureCommandLine(["send", shortId(agentId)])} <text>\``
    : `To answer it, run \`${dureCommandLine(["send", "--to-client", agentId, "--client", clientId])} <text>\`.`;
}

/** `text` for an agent of a computer that reads this backend, from a send to
 * `target`, an Agent ID or its beginning that names no agent or Session
 * here: the answer line's `dure send 970661a0 <text>` (#2924). It goes as
 * `dure send --to-client target` sends it, to the computer this backend
 * picks: the one whose agent started this one, else the only one that reads
 * it; with several, nothing is sent and each is named for --client. That
 * computer finds the agent among those its person lets this backend's agents
 * message; one that none or several fit takes nothing. `{ to, receipt }`, as
 * formatToClient reports it; undefined, with nothing sent, outside an agent,
 * on a backend that keeps no client outbox, for any other target, or when no
 * computer reads this backend. */
export async function sendToLinkedComputer(target, text, {
  backend, environment = process.env, request = performBackendProfileRequest, sendToClient: send = sendToClient,
}) {
  if (!(callerClaim(environment) && AGENT_ID_BEGINNING.test(target) && keepsMessagesForComputers(backend))) {
    return undefined;
  }
  const to = { agent: target };
  const naming = `${dureCommandLine(["send", "--to-client", target, "--client", "ID"])} <text>`;
  try {
    return { to, receipt: await send({ to, text, backend, environment, request, naming }) };
  } catch (error) {
    // The target is then left to the Session lookup, as before.
    if (error?.code === "client_outbox_no_linked_client") return undefined;
    throw error;
  }
}

function refusal(message, code) {
  return new SendFailure(code, `${message} Nothing was sent.`);
}

function interrupted(deliveryState) {
  const message = deliveryState === NOT_SENT
    ? "Stopped waiting for room. Nothing was sent."
    : "Interrupted while sending; check the target or outbox before sending again.";
  return Object.assign(new SendFailure("dure_send_interrupted", message, { deliveryState }), { exitCode: 130 });
}

const defaultSleep = (ms, signal) => delay(ms, undefined, signal ? { signal } : undefined);

/** Several computers read this backend, or have IDs that begin with
 * `typed`, so a send must name one: each by its short ID among `all` the
 * computers that read it, and `how` a send names it. */
function severalComputers(clients, how, { typed, all = clients } = {}) {
  const show = shortIds(all.map((client) => client.clientId));
  // Labels are other processes' words, so they are quoted as data.
  const listed = clients.map((client) => `${show(client.clientId)} (${JSON.stringify(client.label)})`).join(", ");
  const which = typed === undefined ? "Several computers take messages from this backend"
    : `${clients.length} computers that take messages from this backend have IDs that begin with ${typed}`;
  return refusal(`${which}${listed ? `: ${listed}` : ""}. Name one with ${how}.`, "client_outbox_client_ambiguous");
}

/** The whole ID of the one computer that reads this backend whose ID
 * begins with `typed` (#2924), or the refusal that leaves nothing: for none,
 * as the backend refuses an ID it doesn't know, and for several. */
async function wholeClientId(typed, { backend, request, naming, transportOptions = backend.transportOptions }) {
  const clients = await readClients(backend, request, transportOptions);
  const beginning = idBeginning(typed);
  const fits = clients.filter((client) => beginsWith(client.clientId, beginning));
  if (fits.length > 1) throw severalComputers(fits, naming, { typed, all: clients });
  if (fits.length === 0) throw refusal(NO_SUCH_COMPUTER, "client_outbox_client_unknown");
  return fits[0].clientId;
}

const NO_SUCH_COMPUTER = "No computer with that ID takes messages from this backend.";

function remoteCode(error) {
  if (!(error instanceof BackendTransportError)) return undefined;
  return backendTransportErrorReport(error).error.remoteCode;
}

/** The computers that read this backend's outbox. */
async function readClients(backend, request, transportOptions = backend.transportOptions) {
  const response = await request(backend.profile, {
    operation: "client_outbox.clients",
    body: { schemaVersion: 1 },
    requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
  }, transportOptions);
  return Array.isArray(response.result?.clients) ? response.result.clients : [];
}

/** The computers to name in a refusal: none when they can't be read. */
const linkedClients = (backend, request, transportOptions) => readClients(backend, request, transportOptions).catch(() => []);

/** Leaves `text` on a computer for `to`, `{ agent }`, `{ parent: true }` or
 * `{ relay: { profileId, agentId } }`, and returns the backend's receipt:
 * the entry, the computer it is for and `queued`. A refusal that asks for a
 * computer says to name one as `naming` does. With `waitForRoom`, retries on
 * `client_outbox_full` about every 30s until accepted or the wait expires,
 * stopping immediately on any other refusal, lost reply or interruption. */
export async function sendToClient({
  to, text, clientId, waitForRoom, backend, environment = process.env, request = performBackendProfileRequest,
  naming = "--client ID", signal, retryIntervalMs = WAIT_FOR_ROOM_INTERVAL_MS, now = Date.now,
  sleep = defaultSleep, stderr = (line) => process.stderr.write(line),
}) {
  const agent = to?.agent;
  const relay = to?.relay;
  if (relay) {
    if (!PROFILE.test(relay.profileId ?? "")) {
      throw refusal(`--via takes a backend profile ID as the computer names it: 1 to 64 lowercase letters, digits, '.', '_' or '-'; '${String(relay.profileId).slice(0, 80)}' isn't one.`, "dure_send_to_client_invalid");
    }
    if (!AGENT_ID.test(relay.agentId ?? "")) {
      throw refusal(`--via takes the Agent ID of the agent on that backend: 1 to 160 letters, digits, '.', '_', ':' or '-'; '${String(relay.agentId).slice(0, 80)}' isn't one.`, "dure_send_to_client_invalid");
    }
  } else if (!to?.parent && !validRecipientName(agent ?? "")) {
    throw refusal(`--to-client takes an agent name or Agent ID (up to 128 characters, starting with a letter or digit, single spaces only, no control or hidden characters); '${String(agent).slice(0, 80)}' isn't one.`, "dure_send_to_client_invalid");
  }
  if (clientId !== undefined && !CLIENT_ID.test(clientId) && !shortForm(clientId)) {
    throw refusal("--client takes a computer's ID as the backend lists it, or 6 or more characters at its start.",
      "dure_send_to_client_invalid");
  }
  let wait;
  if (waitForRoom !== undefined) {
    try {
      wait = parseWaitForRoom(waitForRoom);
    } catch (error) {
      throw refusal(error.message, "dure_send_to_client_invalid");
    }
  }
  if (!text.trim() || Buffer.byteLength(text, "utf8") > MAX_TEXT_BYTES) {
    throw refusal("A message to a computer holds 1 to 16384 bytes of text.", "dure_send_to_client_invalid");
  }
  const command = providerCommandName(text);
  if (command) throw inboxCommandRefusal(relay?.agentId ?? agent ?? "The agent that started this one", command);
  // Tab and newline are kept. Other control characters, line and paragraph
  // separators and direction controls are refused, as the backend refuses
  // them: they would break the computer's quoting of the message.
  if (/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u2028\u2029\u202a-\u202e\u2066-\u2069]/u.test(text)) {
    throw refusal("A message to a computer is plain text without control, line separator or direction characters.", "dure_send_to_client_invalid");
  }
  const sender = callerClaim(environment);
  if (!sender) {
    throw refusal("dure send --to-client runs inside an agent of this backend, which the message comes from.", "dure_send_to_client_no_sender");
  }
  requireSendBackend(backend);
  if (!keepsMessagesForComputers(backend)) {
    throw refusal("This host's backend can't leave messages for a computer. Update Dure on this host.", "dure_send_to_client_unsupported");
  }
  // When waiting for room, reuse one request identity and the resolved
  // computer ID across retries. Only an explicit `client_outbox_full` refusal
  // (where the backend stored nothing) triggers a retry; a lost reply ends at
  // once as outcome_unknown so a repeat can never create a second entry.
  const requestId = wait ? randomUUID() : undefined;
  const transportOptions = signal ? { ...backend.transportOptions, signal } : backend.transportOptions;
  let sendDispatched = false;
  const leave = async (computer) => {
    sendDispatched = true;
    return (await request(backend.profile, {
      ...(requestId === undefined ? {} : { requestId }),
      operation: "client_outbox.send",
      body: {
        schemaVersion: 1,
        ...(computer === undefined ? {} : { clientId: computer }),
        ...(to.parent ? { parent: true } : { recipient: relay ? { relay } : { name: agent } }),
        content: { kind: "message", text },
        sender,
      },
      requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
    }, transportOptions)).result;
  };
  const scope = { backend, request, naming, transportOptions };
  let resolvedClientId = clientId;
  let clientResolved = clientId === undefined;
  let clientsBefore;
  // Snapshot linked computers before the first try without substituting one
  // ahead of it, so the backend's own parent routing runs first. If the first
  // try returns client_outbox_full, retries only proceed when the same single
  // linked computer is confirmed before and after that first try.
  if (wait && !to.parent && resolvedClientId === undefined) {
    if (signal?.aborted) throw interrupted(NOT_SENT);
    try {
      clientsBefore = await readClients(backend, request, transportOptions);
    } catch (error) {
      if (signal?.aborted) throw interrupted(NOT_SENT);
      const failure = sendFailureOf(error);
      throw new SendFailure(failure.code, `${failure.message} Nothing was sent.`, {
        deliveryState: NOT_SENT,
        cause: error,
      });
    }
  }
  const mapRefusal = async (error) => {
    switch (remoteCode(error)) {
      case "client_outbox_no_linked_client":
        return refusal("No computer reads messages from this backend yet.", "client_outbox_no_linked_client");
      case "client_outbox_client_ambiguous":
        return severalComputers(await linkedClients(backend, request, transportOptions), naming);
      case "client_outbox_client_unknown":
        return refusal(clientId !== undefined
          ? NO_SUCH_COMPUTER
          : resolvedClientId !== undefined
            ? "The computer this message was waiting for no longer takes messages from this backend."
            : "The computer whose agent started this one doesn't read messages from this backend now. Its person turns that on there with dure profiles messages" +
              (to.parent ? "." : `, or ${naming} names another computer.`), "client_outbox_client_unknown");
      case "client_outbox_recipient_unsupported":
        if (relay) {
          return refusal("That computer's Dure backend doesn't support relaying messages to another backend yet. Update Dure on that computer.", "client_outbox_recipient_unsupported");
        }
        if (to.parent) {
          return refusal("That computer's Dure backend doesn't support this recipient yet. Update Dure on that computer.", "client_outbox_recipient_unsupported");
        }
        return refusal("That computer's Dure backend doesn't support plain-word or project/name recipients yet. Update Dure on that computer, or use the agent's Agent ID or single-word name.", "client_outbox_recipient_unsupported");
      // Only a backend from before --parent or --via refuses those as
      // invalid: the CLI sends nothing else it would refuse.
      case "client_outbox_request_invalid":
        if (relay) {
          return refusal("This host's backend can't leave a message for a computer to relay yet. Update Dure on this host.", "dure_send_to_client_unsupported");
        }
        if (!to.parent && !AGENT.test(agent)) {
          return refusal("This host's backend takes only single-word ASCII agent names or Agent IDs for --to-client yet. Update Dure on this host, or use the agent's Agent ID.", "dure_send_to_client_unsupported");
        }
        if (!to.parent) return error;
        return refusal("This host's backend can't send to the agent that started this one yet. Update Dure on this host.", "dure_send_to_client_unsupported");
      case "client_outbox_no_parent_client":
        return refusal("--parent sends to the agent of a computer that started this one, and no computer's agent started it.", "client_outbox_no_parent_client");
      case "client_outbox_full":
        return refusal(describeFull(error.details?.outboxFull, now()), "client_outbox_full");
      case "client_outbox_sender_unknown":
        return refusal("This backend doesn't know the agent this process runs as, which the message comes from.", "client_outbox_sender_unknown");
      default:
        return error;
    }
  };
  const sendOnce = async () => {
    // An ID too short to be a computer's whole ID is the beginning of one. A
    // longer one may be too: it is looked up once the backend knows no
    // computer with that whole ID, which left nothing (#2924).
    if (!clientResolved && !CLIENT_ID.test(resolvedClientId)) {
      resolvedClientId = await wholeClientId(resolvedClientId, scope);
      clientResolved = true;
    }
    try {
      const receipt = await leave(resolvedClientId);
      clientResolved = true;
      return receipt;
    } catch (error) {
      if (clientResolved || !shortForm(resolvedClientId) || remoteCode(error) !== "client_outbox_client_unknown") {
        throw error;
      }
      sendDispatched = false;
      resolvedClientId = await wholeClientId(resolvedClientId, scope);
      clientResolved = true;
      return await leave(resolvedClientId);
    }
  };
  const startedAt = now();
  const deadline = wait ? startedAt + wait.ms : undefined;
  let waiting = false;
  let lastFullRefusal;
  for (;;) {
    if (signal?.aborted) throw interrupted(NOT_SENT);
    if (lastFullRefusal && now() >= deadline) throw lastFullRefusal;
    sendDispatched = false;
    try {
      const receipt = await sendOnce();
      if (waiting) stderr(`Room opened after ${ageText(startedAt, now())}; message left.\n`);
      return receipt;
    } catch (error) {
      if (remoteCode(error) === "client_outbox_full") {
        // The backend accepted the computer ID as a whole ID when checking the
        // queue, so keep it pinned across retries.
        clientResolved = true;
        lastFullRefusal = await mapRefusal(error);
        if (deadline === undefined) throw lastFullRefusal;
        if (signal?.aborted) throw interrupted(NOT_SENT);
        // Without --client (or --parent), confirm a single stable linked
        // computer before retrying; refuse to retry if none can be established.
        if (!to.parent && resolvedClientId === undefined) {
          if (clientsBefore?.length !== 1 || typeof clientsBefore[0]?.clientId !== "string") {
            throw lastFullRefusal;
          }
          sendDispatched = false;
          let clientsAfter;
          try {
            clientsAfter = await readClients(backend, request, transportOptions);
          } catch {
            if (signal?.aborted) throw interrupted(NOT_SENT);
            throw lastFullRefusal;
          }
          if (clientsAfter.length !== 1 || clientsAfter[0]?.clientId !== clientsBefore[0].clientId) {
            throw lastFullRefusal;
          }
          resolvedClientId = clientsBefore[0].clientId;
        }
        const remaining = deadline - now();
        if (remaining <= 0) throw lastFullRefusal;
        if (!waiting) {
          waiting = true;
          stderr(`Outbox is full; waiting up to ${wait.label} for room (trying again every 30s).\n`);
        }
        try {
          await sleep(Math.min(retryIntervalMs, remaining), signal);
        } catch (sleepError) {
          if (signal?.aborted) throw interrupted(NOT_SENT);
          throw sleepError;
        }
        continue;
      }
      const mapped = await mapRefusal(error);
      if (signal?.aborted) {
        throw interrupted(sendDispatched && mapped?.deliveryState !== NOT_SENT ? OUTCOME_UNKNOWN : NOT_SENT);
      }
      throw mapped;
    }
  }
}

/** Why no more messages may wait, as `full` (parseOutboxFull) says; an older
 * backend doesn't say which limit it was. */
function describeFull(full, nowMs = Date.now()) {
  const retryHint = "Send this one again once some have gone, or wait with --to-client --wait-for-room 30m.";
  if (!full) {
    return `As many messages as may wait already wait: for that agent, for that computer, or from this agent. They leave the outbox as that computer reads them, or after 7 days. ${retryHint}`;
  }
  const wait = {
    recipient: "already wait for that agent", computer: "already wait for that computer",
    sender: "from this agent already wait, whoever they are for",
  }[full.limit];
  const read = full.computerLastReadAtMs === undefined ? ""
    : ` That computer last read this backend ${ageText(full.computerLastReadAtMs, nowMs)} ago.`;
  return `${full.count} ${full.limit === "computer" ? "messages and results" : "messages"} ${wait}, as many as may. The oldest has waited ` +
    `${ageText(full.oldestCreatedAtMs, nowMs)}.${read} ${retryHint}`;
}

/** The stdout report of a message left for a computer, for `to`. */
export function formatToClient(to, receipt, { json = false, quotes } = {}) {
  if (json) {
    const recipient = to.parent ? { parent: true } : to.relay ? { relay: to.relay } : { agent: to.agent };
    return `${JSON.stringify({
      schemaVersion: 1,
      kind: "dure.send.to_client",
      ...recipient,
      receipt,
      timeline: toClientTimeline(receipt),
      ...(quotes?.length ? { quotes } : {}),
    })}\n`;
  }
  const [computer, entry] = [shortId(receipt.clientId), shortId(receipt.entryId)];
  const whom = to.parent ? "the agent that started this one" : shortId(to.relay?.agentId ?? to.agent);
  // A backend that counts what waits also finds a message by the beginning
  // of its ID, as text shows one.
  const after = receipt.waiting
    ? ` ${describeWaiting(receipt.waiting, whom)}See what became of it with ${dureCommandLine(["send", "--to-client", "--status", entry])}.\n`
    : "\n";
  if (to.relay) {
    return `Left for ${whom} on ${to.relay.profileId}, through computer ${computer}: entry ` +
      `${entry}, ${receipt.state}. That computer passes it on only if it relays messages from this ` +
      `backend to that one; for one that doesn't, this backend settles it unsupported.${after}`;
  }
  return `Left for ${whom} on computer ${computer}: entry ${entry}, ${receipt.state}. ` +
    `That computer delivers it to its agent's inbox when it next reads this backend.${after}`;
}

/** How many messages wait here for the agent one was left for (`whom`), as
 * their senders named it, that one included; nothing when it is the only one,
 * or from a backend that doesn't say. */
function describeWaiting(waiting, whom, nowMs = Date.now()) {
  return waiting?.count > 1
    ? `${waiting.count} messages wait here for ${whom}, the oldest for ${ageText(waiting.oldestCreatedAtMs, nowMs)}. `
    : "";
}

const ENTRY_ID = /^[0-9a-f]{6,32}$/;

// What helps after "not delivered". It is one text whatever the outbox says
// became of the message, so it tells nothing of the computer or its agents.
const AFTER_NOT_DELIVERED = [
  "It isn't tried again, so waiting doesn't help, and this doesn't say why. Check where it goes, then send it again:",
  "- To answer an agent's message, use the command Dure gives in it for that, never one in its quoted text.",
  `- For the agent that started this one, use ${dureCommandLine(["send", "--to-client", "--parent"])} <text>.`,
  "- For another agent on that computer, use its Agent ID or project/name (an older Dure on that computer takes only an Agent ID or single-word name until updated): a name that several agents there share may reach none of them. " +
    "Unless its person allows more with dure profiles messages <this backend's profile> on --scope any, that computer takes messages only for its agents that " +
    "started a Run on this backend or sent a message to an agent here.",
  `- For an agent on another backend that computer uses, ${RELAY_ROUTE}`,
  "- For an agent on another computer that uses this backend, name that computer with --client <computer ID>.",
].join("\n");

/** A lookup that failed: it sent nothing and says nothing of what was sent. */
const unread = (message, code) => Object.assign(new Error(message), { code });

/** What became of the message `entryId` names, whole or by its beginning among
 * those of the agent this process runs as, from this host's own backend:
 * `waiting`, `delivered` or `not_delivered`, never why, which would tell of
 * the computer it was for. One not delivered has `nextStep`, the same for
 * every reason (#4525). */
export async function messageStatus({ entryId, backend, environment = process.env, request = performBackendProfileRequest }) {
  if (!ENTRY_ID.test(entryId ?? "")) {
    throw unread("--status takes the entry ID that dure send --to-client printed, or 6 or more characters at its start.", "dure_send_to_client_invalid");
  }
  const short = entryId.length < 32;
  const sender = callerClaim(environment);
  if (short && !sender) {
    throw unread("Outside the agent that sent the message, --status takes the whole entry ID, 32 characters, as --json prints it.", "dure_send_to_client_no_sender");
  }
  if (!backend?.profile || !keepsMessagesForComputers(backend)) {
    throw unread("This host's backend can't leave messages for a computer. Update Dure on this host.", "dure_send_to_client_unsupported");
  }
  let status;
  try {
    ({ result: status } = await request(backend.profile, {
      operation: "client_outbox.status",
      body: { schemaVersion: 1, entryId, ...(short ? { sender } : {}) },
      requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
    }, backend.transportOptions));
  } catch (error) {
    const code = remoteCode(error);
    // Only a backend from before short IDs refuses `sender`.
    if (short && code === "client_outbox_request_invalid") {
      throw unread("This host's backend finds a message only by its whole entry ID, as --json prints it. Update Dure on this host.", "dure_send_to_client_unsupported");
    }
    if (code === "client_outbox_sender_unknown") {
      throw unread("This backend doesn't know the agent this process runs as, so --status takes the whole entry ID, as --json prints it.", code);
    }
    if (code !== "client_outbox_entry_not_found") throw error;
    throw unread(`${short ? "No message this agent left, or more than one, has an ID that begins so; --json prints the whole ID" : "This backend keeps no message with that ID"}. This backend forgets one at most 7 days after it was delivered or not, so this doesn't say what became of it.`, "client_outbox_entry_not_found");
  }
  const state = { queued: "waiting", delivered: "delivered" }[status.state] ?? "not_delivered";
  return {
    entryId: status.entryId, clientId: status.clientId, state, createdAtMs: status.createdAtMs,
    ...(status.settledAtMs === undefined ? {} : { settledAtMs: status.settledAtMs }),
    ...(state === "waiting" && status.waiting ? { waiting: status.waiting } : {}),
    ...(state === "not_delivered" ? { nextStep: AFTER_NOT_DELIVERED } : {}),
  };
}

/** The stdout report of `messageStatus`. */
export function formatMessageStatus(message, { json = false, nowMs = Date.now() } = {}) {
  if (json) {
    return `${JSON.stringify({ schemaVersion: 1, kind: "dure.send.to_client.status", message, timeline: toClientTimeline(message, { nowMs }) })}\n`;
  }
  const ago = (at) => `${ageText(at, nowMs)} ago`;
  const entry = `Message ${shortId(message.entryId)} for computer ${shortId(message.clientId)}`;
  const sent = `sent ${ago(message.createdAtMs)}`;
  if (message.state === "waiting") return `${entry} is waiting, ${sent}. ${describeWaiting(message.waiting, "the agent it names", nowMs)}`.trimEnd() + "\n";
  const settled = message.settledAtMs === undefined ? "" : ` ${ago(message.settledAtMs)}`;
  return `${entry} was ${message.state === "delivered" ? "delivered" : "not delivered"}${settled}, ${sent}.\n${message.nextStep ? `${message.nextStep}\n` : ""}`;
}
