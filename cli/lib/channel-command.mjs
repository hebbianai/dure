import { randomUUID } from "node:crypto";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";

// `dure channel`: the channels of the person's personal workspace, on the
// backend that runs their agents (#2651). A command from an agent's own shell
// or terminal speaks as that agent; any other speaks as the person.

const TEAM_CAPABILITY = "team.v1";
/** The most channels one page lists: the backend's own page bound. */
const PAGE = 50;
/** The most pages a name is looked for in. */
const MOST_PAGES = 20;
const REQUEST_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/u;

const CHANNEL_HELP = `dure channel — talk with your agents in your personal workspace (Beta)

  dure channel list [--backend ID] [--json]
  dure channel post CHANNEL TEXT... [--reply-to N] [--request-id KEY]
                    [--backend ID] [--json]

Your personal workspace is kept by the backend that runs your agents. Only you
and the agents of that backend you add come in. Turn it on, make channels and
add agents in the app's Channels view.

Run in an agent's own shell or terminal, a command speaks as that agent, which
must have been added; anywhere else it speaks as you. list shows the channels
the speaker reads. CHANNEL is a channel's name, with or without #, or its id.
After a lone --, the rest is TEXT, even what looks like an option. --reply-to N
posts in the thread of message N. A post sent again with the same --request-id
is posted once by the same speaker; a post that may not have gone through says
its request id.

Exit status: 0 done, 2 refused or failed.`;

function usage(message) {
  return new Error(`${message}\n\n${CHANNEL_HELP}`);
}

const VALUE_FLAGS = {
  list: new Set(["--backend"]),
  post: new Set(["--backend", "--reply-to", "--request-id"]),
};

/** What `dure channel ARGS` asks for. A usage error throws. */
export function parseChannelCommand(args) {
  const [action, ...rest] = args;
  if (action === undefined || ["help", "--help", "-h"].includes(action)) {
    return { action: "help" };
  }
  if (!Object.hasOwn(VALUE_FLAGS, action)) {
    throw usage(`Unknown dure channel command: ${action}.`);
  }
  const options = {};
  const positional = [];
  for (let index = 0; index < rest.length; index += 1) {
    const argument = rest[index];
    if (argument === "--") {
      positional.push(...rest.slice(index + 1));
      break;
    }
    if (argument === "--help" || argument === "-h") return { action: "help" };
    if (argument === "--json") {
      if (options.json) throw usage("--json was given twice.");
      options.json = true;
      continue;
    }
    if (VALUE_FLAGS[action].has(argument)) {
      const value = rest[index + 1];
      if (value === undefined || value.startsWith("--")) {
        throw usage(`${argument} needs a value.`);
      }
      const key = argument.slice(2);
      if (Object.hasOwn(options, key)) throw usage(`${argument} was given twice.`);
      options[key] = value;
      index += 1;
      continue;
    }
    if (argument.startsWith("--")) throw usage(`Unknown option ${argument}.`);
    positional.push(argument);
  }
  const parsed = { action, backend: options.backend, json: options.json === true };
  if (action === "list") {
    if (positional.length > 0) throw usage("dure channel list takes no channel.");
    return parsed;
  }
  const [channel, ...words] = positional;
  const text = words.join(" ");
  if (!channel) throw usage("Name the channel to post in.");
  if (!text.trim()) throw usage("Write what to post.");
  const replyTo = options["reply-to"];
  if (replyTo !== undefined && !(/^\d+$/u.test(replyTo) && Number(replyTo) >= 1 &&
      Number.isSafeInteger(Number(replyTo)))) {
    throw usage("--reply-to needs the number of a message.");
  }
  const requestId = options["request-id"];
  if (requestId !== undefined && !REQUEST_ID.test(requestId)) {
    throw usage("--request-id takes up to 128 letters, digits and . _ : -, starting with a letter or digit.");
  }
  return {
    ...parsed,
    channel,
    text,
    ...(replyTo === undefined ? {} : { replyTo: Number(replyTo) }),
    ...(requestId === undefined ? {} : { requestId }),
  };
}

/** Runs `dure channel ...` and returns its exit status. */
export async function runChannelCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    output = (text) => process.stdout.write(`${text}\n`),
    errorOutput = (text) => process.stderr.write(`${text}\n`),
    environment = process.env,
    newRequestId = () => `cli-${randomUUID()}`,
  },
) {
  const command = parseChannelCommand(args);
  if (command.action === "help") {
    output(CHANNEL_HELP);
    return 0;
  }
  let backend;
  // A post's key, so that sending it again posts it once; said when the post
  // may have gone through but its answer didn't come back.
  const requestId = command.action === "post" ? (command.requestId ?? newRequestId()) : undefined;
  let sent = false;
  try {
    backend = await resolveBackend({
      backend: command.backend,
      backendSpecified: command.backend !== undefined,
    });
    if (backend.error) throw backend.error;
    const speaker = callerClaim(environment);
    const send = async (operation, field, value) => {
      const body = { schemaVersion: 1, [field]: value, ...(speaker ? { agent: speaker } : {}) };
      const request = { operation, body, requiredCapabilities: [TEAM_CAPABILITY] };
      return (await requestBackend(backend.profile, request, backend.transportOptions)).result;
    };
    const ask = (query) => send("team.personal_query", "query", query);
    const run = (change) => send("team.personal_command", "command", change);
    if (command.action === "list") {
      const listed = await channels(ask);
      if (listed.refused) return refused(listed.refused, command, { output, errorOutput });
      if (command.json) output(JSON.stringify({ channels: listed.items.map(channelJson) }));
      else output(listText(listed.items));
      return 0;
    }
    const found = await findChannel(ask, command.channel);
    if (found.refused) return refused(found.refused, command, { output, errorOutput });
    if (!found.conversation) {
      return refused(
        { code: "channel_unknown", message: `No channel ${command.channel} is yours to read. dure channel list shows them.` },
        command,
        { output, errorOutput },
      );
    }
    sent = true;
    const posted = await run({
      do: "post",
      conversation: found.conversation.id,
      ...(command.replyTo === undefined ? {} : { thread: command.replyTo }),
      body: command.text,
      clientId: requestId,
    });
    const answer = decided(posted);
    if (answer.refused) return refused(answer.refused, command, { output, errorOutput, requestId });
    const { seq, notDelivered = [] } = answer.done;
    if (command.json) {
      output(JSON.stringify({
        channel: channelJson({ conversation: found.conversation }),
        seq,
        requestId,
        ...(notDelivered.length > 0 ? { notDelivered } : {}),
      }));
    } else {
      output(`Posted message ${seq} in #${found.conversation.name ?? found.conversation.id}.${missedText(notDelivered)}`);
    }
    return 0;
  } catch (error) {
    const failure = backendRequestFailure(error, backend?.profile);
    if (command.json) {
      output(JSON.stringify({ error: { ...failure, ...(sent ? { requestId } : {}) } }));
    } else {
      // Only a failure without the backend's answer leaves the post in doubt.
      const again = sent && failure.remoteCode === undefined
        ? ` It may have been posted: send it again from the same shell with --request-id ${requestId} to post it once.`
        : "";
      errorOutput(`${errorText(failure, backend?.profile)}${again}`);
    }
    return 2;
  }
}

/** The agents a post named and didn't reach, and the limits that stopped it. */
function missedText(notDelivered) {
  if (notDelivered.length === 0) return "";
  const limits = [...new Set(notDelivered.map((missed) => missed.limit))].join(", ");
  const agents = notDelivered.length === 1 ? "1 agent it names was" : `${notDelivered.length} agents it names were`;
  return ` ${agents} not reached: a limit stopped it (${limits}).`;
}

/** Every channel the speaker reads, page by page, or why not. */
async function channels(ask) {
  const items = [];
  let after;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const answer = decided(
      await ask({ read: "conversations", limit: PAGE, ...(after === undefined ? {} : { after }) }),
    );
    if (answer.refused) return answer;
    const listed = answer.done;
    items.push(...listed.items.filter((item) => item.conversation?.kind === "channel"));
    if (!listed.next) break;
    after = listed.next;
  }
  return { items };
}

/** The channel `named` names: by its id, or else by its name. */
async function findChannel(ask, named) {
  const listed = await channels(ask);
  if (listed.refused) return listed;
  const conversations = listed.items.map((item) => item.conversation);
  const byId = conversations.find((conversation) => conversation.id === named);
  if (byId) return { conversation: byId };
  const name = named.startsWith("#") ? named.slice(1) : named;
  return { conversation: conversations.find((conversation) => conversation.name === name) };
}

/** What the backend's answer came to: what was done, or a refusal. */
function decided(result) {
  if (result?.refused) {
    return { refused: { code: result.refused.refused, why: result.refused.why } };
  }
  if (result?.refusedAtHome) return { refused: { code: result.refusedAtHome, atHome: true } };
  return { done: result?.answer?.with ?? result?.reply };
}

function channelJson({ conversation, unread }) {
  return {
    id: conversation.id,
    name: conversation.name ?? null,
    visibility: conversation.visibility,
    lastSeq: conversation.lastSeq,
    ...(unread === undefined ? {} : { unread }),
  };
}

function listText(items) {
  if (items.length === 0) return "No channels yet. Make one in the app's Channels view.";
  return items
    .map(({ conversation, unread }) => {
      const name = `#${conversation.name ?? conversation.id}`;
      return unread > 0 ? `${name}  ${unread} unread` : name;
    })
    .join("\n");
}

/** What the workspace or this backend refused, said so. */
function refused(refusal, command, { output, errorOutput, requestId }) {
  const message = refusal.message ?? refusalText(refusal);
  if (command.json) {
    output(JSON.stringify({ error: { code: refusal.code, message, ...(requestId ? { requestId } : {}) } }));
  } else {
    errorOutput(message);
  }
  return 2;
}

function refusalText({ code, why, atHome }) {
  switch (code) {
    case "not_registered":
      return "This agent is not in your personal workspace. Add it in the app's Channels view.";
    case "unknown_agent":
      return "That agent doesn't run on this backend: only its own agents come into your personal workspace.";
    case "too_long":
      return "The text is longer than a message may be (16 KiB).";
    case "unknown_conversation":
      return "That channel is not there any more. dure channel list shows the channels.";
    case "unknown_message":
      return "There is no message with that number to reply to.";
    case "client_id_reused":
      return "That --request-id was already used for a post in another channel. Choose another.";
    case "denied":
      return `Not allowed here${typeof why === "string" ? ` (${why})` : ""}.`;
    default: {
      const detail = why === undefined ? "" : `: ${JSON.stringify(why)}`;
      return `${atHome ? "This backend" : "Your personal workspace"} refused it (${code}${detail}).`;
    }
  }
}

function errorText(error, profile) {
  const { code, remoteCode, message, capability } = error;
  if (
    code === "backend_transport_capability_missing" ||
    code === "backend_transport_profile_capability_missing"
  ) {
    return `This backend is too old for dure channel (${capability ?? TEAM_CAPABILITY}). ${backendUpdateAdvice(profile)}.`;
  }
  switch (remoteCode ?? code) {
    case "team_personal_off":
      return "Your personal workspace is off on this backend. Turn it on in the app's Channels view.";
    case "team_agent_unknown":
      return "This shell says it runs an agent this backend doesn't have, so nothing was sent.";
    case "team_not_hosted":
      return "This backend isn't the one that serves your personal workspace right now. Try again in a moment.";
    default:
      return `Could not reach your personal workspace: ${message} (${remoteCode ?? code}).`;
  }
}
