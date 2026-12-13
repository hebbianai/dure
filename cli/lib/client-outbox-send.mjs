/**
 * `dure send --to-client AGENT`: an agent on this backend leaves a message
 * for an agent on a computer that uses this backend (#1799).
 *
 * The message goes into this backend's client outbox (`client_outbox.v1`).
 * The computer reads it over the backend profile it holds, delivers it to
 * its own agent's inbox and settles it. Nothing here reaches the computer,
 * and the computer writes nothing to a terminal. The backend names the
 * sending agent itself, from the Agent or Session this process runs as.
 */
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { CALLER_AGENT_ID_ENVIRONMENT } from "./contracts/caller-agent-environment.mjs";
import { callerSession } from "./contracts/caller-session.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { requireSendBackend } from "./send-backend-refusal.mjs";

export const CLIENT_OUTBOX_CAPABILITY = "client_outbox.v1";
const MAX_TEXT_BYTES = 16 * 1024;
// An agent name or Agent ID on the computer: a plain token, as the backend
// checks it (crates/dure-app/src/client_outbox.rs `agent_name`).
const AGENT = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,63}$/;
const CLIENT_ID = /^[a-z0-9-]{16,64}$/;

/** The flags that make a send `--to-client`, read before the shared option
 * parser: `--to-client AGENT` and `--client ID`. `toClient` is undefined when
 * the send is an ordinary one. */
export function extractToClient(args) {
  const remaining = [];
  const values = {};
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    if (argument !== "--to-client" && argument !== "--client") {
      remaining.push(argument);
      continue;
    }
    if (values[argument] !== undefined) throw new Error(`Choose ${argument} once`);
    const value = args[++index];
    if (!value || value.startsWith("-")) {
      throw new Error(argument === "--to-client" ? "--to-client requires an agent name or Agent ID" : "--client requires a computer ID");
    }
    values[argument] = value;
  }
  if (values["--client"] !== undefined && values["--to-client"] === undefined) {
    throw new Error("--client applies only with --to-client");
  }
  return { toClient: values["--to-client"], clientId: values["--client"], remaining };
}

function refusal(message, code) {
  return Object.assign(new Error(`${message} Nothing was sent.`), { code });
}

/** What this process says about the agent it runs as: a Chat agent's own
 * Agent, or the exact Session a terminal agent runs in. */
function senderClaim(environment) {
  const agentId = environment[CALLER_AGENT_ID_ENVIRONMENT];
  if (isDureDomainIdV1(agentId)) return { agentId };
  const session = callerSession(environment);
  return session ? { session } : null;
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

/** Leaves `text` for `agent` on a computer, and returns the backend's
 * receipt: the entry, the computer it is for and `queued`. */
export async function sendToClient({
  agent, text, clientId, backend, environment = process.env, request = performBackendProfileRequest,
}) {
  if (!AGENT.test(agent ?? "")) {
    throw refusal(`--to-client takes an agent name or Agent ID of 1 to 64 letters, digits, '.', '_', '-' or '/'; '${String(agent).slice(0, 80)}' isn't one.`, "dure_send_to_client_invalid");
  }
  if (clientId !== undefined && !CLIENT_ID.test(clientId)) {
    throw refusal("--client takes a computer ID as the backend lists it.", "dure_send_to_client_invalid");
  }
  if (!text.trim() || Buffer.byteLength(text, "utf8") > MAX_TEXT_BYTES) {
    throw refusal("A message to a computer holds 1 to 16384 bytes of text.", "dure_send_to_client_invalid");
  }
  // Tab and newline are kept; other control characters are refused, as the
  // backend refuses them.
  if (/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/u.test(text)) {
    throw refusal("A message to a computer is plain text without control characters.", "dure_send_to_client_invalid");
  }
  const sender = senderClaim(environment);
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
        recipient: { name: agent },
        content: { kind: "message", text },
        sender,
      },
      requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
    }, backend.transportOptions);
    return response.result;
  } catch (error) {
    switch (remoteCode(error)) {
      case "client_outbox_no_linked_client":
        throw refusal("No computer takes messages from this backend. The person turns messages on for this host on their computer.", "client_outbox_no_linked_client");
      case "client_outbox_client_ambiguous": {
        const clients = await linkedClients(backend, request);
        const listed = clients.map((client) => `${client.clientId} (${client.label})`).join(", ");
        throw refusal(`Several computers take messages from this backend${listed ? `: ${listed}` : ""}. Name one with --client ID.`, "client_outbox_client_ambiguous");
      }
      case "client_outbox_client_unknown":
        throw refusal("No computer with that ID takes messages from this backend.", "client_outbox_client_unknown");
      case "client_outbox_full":
        throw refusal("Too many messages wait for that computer, or from this agent. Send again once the computer has read them.", "client_outbox_full");
      case "client_outbox_sender_unknown":
        throw refusal("This backend doesn't know the agent this process runs as, which the message comes from.", "client_outbox_sender_unknown");
      default:
        throw error;
    }
  }
}

/** The stdout report of a message left for a computer. */
export function formatToClient(agent, receipt, { json = false } = {}) {
  if (json) {
    return `${JSON.stringify({ schemaVersion: 1, kind: "dure.send.to_client", agent, receipt })}\n`;
  }
  return `Left for ${agent} on computer ${receipt.clientId}: entry ${receipt.entryId}, ${receipt.state}. ` +
    "That computer delivers it to its agent's inbox when it next reads this backend.\n";
}
