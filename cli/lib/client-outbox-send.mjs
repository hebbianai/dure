/**
 * `dure send --to-client AGENT`: an agent on this backend leaves a message
 * for an agent on a computer that uses this backend (#1799). An agent that an
 * agent of a computer started here sends to that computer unless --client
 * names another, and `--to-client --parent` sends to that agent itself.
 *
 * The message goes into this backend's client outbox (`client_outbox.v1`).
 * The computer reads it over the backend profile it holds, delivers it to
 * its own agent's inbox and settles it. Nothing here reaches the computer,
 * and the computer writes nothing to a terminal. The backend names the
 * sending agent itself, from the Agent or Session this process runs as.
 */
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { requireSendBackend } from "./send-backend-refusal.mjs";
import { SendFailure } from "./send-failure.mjs";

export const CLIENT_OUTBOX_CAPABILITY = "client_outbox.v1";
const MAX_TEXT_BYTES = 16 * 1024;
// An agent name or Agent ID on the computer: a plain token, as the backend
// checks it (crates/dure-app/src/client_outbox.rs `agent_name`).
const AGENT = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,63}$/;
const CLIENT_ID = /^[a-z0-9-]{16,64}$/;

/** A send `--to-client` starts with it: `dure send --to-client AGENT
 * [--client ID] <text...>`, or `--to-client --parent` for the agent of a
 * computer that started this one. Any other send is left exactly as it was,
 * so a message's own words may still say `--client` or `--to-client`.
 * `toClient` is `{ agent }` or `{ parent: true }`, and undefined for an
 * ordinary send. */
export function extractToClient(args) {
  if (args[0] !== "--to-client") return { toClient: undefined, clientId: undefined, remaining: args };
  const named = args[1];
  if (!named || (named.startsWith("-") && named !== "--parent")) {
    throw new Error("--to-client requires an agent name or Agent ID, or --parent");
  }
  const toClient = named === "--parent" ? { parent: true } : { agent: named };
  const remaining = [];
  let clientId;
  for (let index = 2; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    // `--parent` names the recipient, so it goes nowhere but first: elsewhere
    // the shared parser would take the next word of the message as its value.
    if (argument === "--parent") throw new Error("--parent goes right after --to-client, in place of the agent");
    if (argument !== "--client") {
      remaining.push(argument);
      continue;
    }
    if (clientId !== undefined) throw new Error("Choose --client once");
    clientId = args[++index];
    if (!clientId || clientId.startsWith("-")) throw new Error("--client requires a computer ID");
  }
  if (toClient.parent && clientId !== undefined) {
    throw new Error("--to-client --parent goes to the computer whose agent started this one, so it takes no --client");
  }
  return { toClient, clientId, remaining };
}

function refusal(message, code) {
  return new SendFailure(code, `${message} Nothing was sent.`);
}

function remoteCode(error) {
  if (!(error instanceof BackendTransportError)) return undefined;
  return backendTransportErrorReport(error).error.remoteCode;
}

async function linkedClients(backend, request) {
  try {
    const response = await request(backend.profile, {
      operation: "client_outbox.clients",
      body: { schemaVersion: 1 },
      requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
    }, backend.transportOptions);
    return Array.isArray(response.result?.clients) ? response.result.clients : [];
  } catch {
    return [];
  }
}

/** Leaves `text` on a computer for `to`, `{ agent }` or `{ parent: true }`,
 * and returns the backend's receipt: the entry, the computer it is for and
 * `queued`. */
export async function sendToClient({
  to, text, clientId, backend, environment = process.env, request = performBackendProfileRequest,
}) {
  const agent = to?.agent;
  if (!to?.parent && !AGENT.test(agent ?? "")) {
    throw refusal(`--to-client takes an agent name or Agent ID of 1 to 64 letters, digits, '.', '_', '-' or '/'; '${String(agent).slice(0, 80)}' isn't one.`, "dure_send_to_client_invalid");
  }
  if (clientId !== undefined && !CLIENT_ID.test(clientId)) {
    throw refusal("--client takes a computer ID as the backend lists it.", "dure_send_to_client_invalid");
  }
  if (!text.trim() || Buffer.byteLength(text, "utf8") > MAX_TEXT_BYTES) {
    throw refusal("A message to a computer holds 1 to 16384 bytes of text.", "dure_send_to_client_invalid");
  }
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
  if (!backend.profile.expected?.capabilities?.includes(CLIENT_OUTBOX_CAPABILITY)) {
    throw refusal("This host's backend can't leave messages for a computer. Update Dure on this host.", "dure_send_to_client_unsupported");
  }
  try {
    const response = await request(backend.profile, {
      operation: "client_outbox.send",
      body: {
        schemaVersion: 1,
        ...(clientId === undefined ? {} : { clientId }),
        ...(to.parent ? { parent: true } : { recipient: { name: agent } }),
        content: { kind: "message", text },
        sender,
      },
      requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
    }, backend.transportOptions);
    return response.result;
  } catch (error) {
    switch (remoteCode(error)) {
      case "client_outbox_no_linked_client":
        throw refusal("No computer reads messages from this backend yet.", "client_outbox_no_linked_client");
      case "client_outbox_client_ambiguous": {
        const clients = await linkedClients(backend, request);
        // Labels are other processes' words, so they are quoted as data.
        const listed = clients.map((client) => `${client.clientId} (${JSON.stringify(client.label)})`).join(", ");
        throw refusal(`Several computers take messages from this backend${listed ? `: ${listed}` : ""}. Name one with --client ID.`, "client_outbox_client_ambiguous");
      }
      case "client_outbox_client_unknown":
        throw refusal(clientId !== undefined
          ? "No computer with that ID takes messages from this backend."
          : "The computer whose agent started this one doesn't read messages from this backend now. Its person turns that on there with dure profiles messages" +
            (to.parent ? "." : ", or --client ID names another computer."), "client_outbox_client_unknown");
      // Only a backend from before --parent refuses a message for the parent
      // as invalid: the CLI sends nothing else it would refuse.
      case "client_outbox_request_invalid":
        if (!to.parent) throw error;
        throw refusal("This host's backend can't send to the agent that started this one yet. Update Dure on this host.", "dure_send_to_client_unsupported");
      case "client_outbox_no_parent_client":
        throw refusal("--parent sends to the agent of a computer that started this one, and no computer's agent started it.", "client_outbox_no_parent_client");
      case "client_outbox_full":
        throw refusal("As many messages as may wait already wait: for that agent, for that computer, or from this agent. They leave the outbox as that computer reads them, or after 7 days.", "client_outbox_full");
      case "client_outbox_sender_unknown":
        throw refusal("This backend doesn't know the agent this process runs as, which the message comes from.", "client_outbox_sender_unknown");
      default:
        throw error;
    }
  }
}

/** The stdout report of a message left for a computer, for `to`. */
export function formatToClient(to, receipt, { json = false } = {}) {
  if (json) {
    const recipient = to.parent ? { parent: true } : { agent: to.agent };
    return `${JSON.stringify({ schemaVersion: 1, kind: "dure.send.to_client", ...recipient, receipt })}\n`;
  }
  const whom = to.parent ? "the agent that started this one" : to.agent;
  return `Left for ${whom} on computer ${receipt.clientId}: entry ${receipt.entryId}, ${receipt.state}. ` +
    "That computer delivers it to its agent's inbox when it next reads this backend.\n";
}
