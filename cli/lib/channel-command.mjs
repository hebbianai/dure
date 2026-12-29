import { missingOptionValue } from "./option-value.mjs";
import { classifyMessageArgs, misplacedMessageOption } from "./message-arguments.mjs";
import { randomUUID } from "node:crypto";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { recentText, readThread, threadJson, threadText } from "./channel-read.mjs";
import { agentDisplayName, matchingAgents } from "./client-registry.mjs";
import { listedNow, listedWord, readAgentNames, unconfirmedNameBackend } from "./listed-agent-names.mjs";
import { nameOrShortId } from "./short-id.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { messagesWithReceipts, unansweredByAgent, unansweredText } from "./personal-receipts.mjs";

// `dure channel`: the channels of the person's personal workspace, on the
// backend that runs their agents (#2651). A command from an agent's own shell
// or terminal speaks as that agent; any other speaks as the person.

export const TEAM_CAPABILITY = "team.v1";
/** The most channels one page lists: the backend's own page bound. */
const PAGE = 50;
/** The most pages a name is looked for in. */
const MOST_PAGES = 20;
const REQUEST_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/u;

const CHANNEL_HELP = `dure channel — talk with your agents in your personal workspace (Beta)

  dure channel list [--backend ID] [--json]
  dure channel unanswered [--backend ID] [--json]
  dure channel post CHANNEL [--reply-to N] [--mention AGENT]...
                    [--request-id KEY] [--backend ID] [--json] [--] TEXT...
  dure channel read CHANNEL N [--backend ID] [--json]
  dure channel read CHANNEL --last N [--backend ID] [--json]

Your personal workspace is kept by the backend that runs your agents. Only you
and the agents of that backend you add come in. Turn it on, make channels and
add agents in the app's Channels view.

Run in an agent's own shell or terminal, a command speaks as that agent, which
must have been added; anywhere else it speaks as you. list shows the channels
the speaker reads, including an agent's own direct conversation with the person.
CHANNEL is a channel's name, with or without #, or its id. Use the listed id
for the direct conversation.
Options may follow the message before --. After --, a separate own option
following message text is refused; put options before -- or quote them inside the message.
Other dashes after -- stay text. --reply-to N
posts in the thread of message N. --mention AGENT names an agent, found as every
dure command finds it (its name, project/name or ID); it gets the message, also
while it works. A post sent again with the same --request-id is posted once by
the same speaker; a post that may not have gone through says its request id.

read shows message N with its thread: the thread's first message, its newest
replies and N, each cut short. It marks the channel read up to N for the
speaker.
--last N reads the latest N messages (1 to 50), with their receipts, through
the same message page the app reads. It marks the displayed page read.

unanswered lists your unanswered direct messages by agent, with Sent or Read
from the same receipts the app shows. It says when its bounded read is partial.

Exit status: 0 done, 2 refused or failed.`;

function usage(message) {
  return new Error(`${message}\n\n${CHANNEL_HELP}`);
}

const VALUE_FLAGS = {
  list: new Set(["--backend"]),
  unanswered: new Set(["--backend"]),
  post: new Set(["--backend", "--reply-to", "--request-id", "--mention"]),
  read: new Set(["--backend", "--last"]),
};
/** The options that may be given more than once, each value kept. */
const REPEATED = new Set(["--mention"]);

/** What `dure channel ARGS` asks for. A usage error throws. */
export function parseChannelCommand(args) {
  const [action, ...rest] = args;
  if (action === undefined || ["help", "--help", "-h"].includes(action)) {
    return { action: "help" };
  }
  if (!Object.hasOwn(VALUE_FLAGS, action)) {
    throw new Error(action === "send"
      ? "Use dure channel post CHANNEL TEXT to send a message."
      : `Unknown dure channel command: ${action}. See dure channel --help.`);
  }
  if (action === "post") {
    const options = Object.fromEntries([...VALUE_FLAGS.post].map((flag) => [flag, 1]));
    const classified = classifyMessageArgs(rest, { leadingPositionals: 1,
      options: { ...options, "--json": 0, "--help": 0, "-h": 0 } });
    if (classified.outcome === "error") throw new Error(misplacedMessageOption(classified.token));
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
      if (value === undefined) throw new Error(missingOptionValue(argument));
      if (value.startsWith("--")) {
        throw usage(`${argument} needs a value.`);
      }
      const key = argument.slice(2);
      if (REPEATED.has(argument)) {
        options[key] = [...(options[key] ?? []), value];
      } else {
        if (Object.hasOwn(options, key)) throw usage(`${argument} was given twice.`);
        options[key] = value;
      }
      index += 1;
      continue;
    }
    if (argument.startsWith("--")) throw usage(`Unknown option ${argument}.`);
    positional.push(argument);
  }
  const parsed = { action, backend: options.backend, json: options.json === true };
  if (action === "list" || action === "unanswered") {
    if (positional.length > 0) throw usage(`dure channel ${action} takes no channel.`);
    return parsed;
  }
  if (action === "read") {
    const [channel, seq, ...more] = positional;
    if (!channel) throw usage("Name the channel to read in.");
    if (options.last !== undefined) {
      if (seq !== undefined || !messageNumber(options.last) || Number(options.last) > PAGE) {
        throw usage("--last takes 1 to 50 messages, without a message number.");
      }
      return { ...parsed, channel, last: Number(options.last) };
    }
    if (seq === undefined || more.length > 0 || !messageNumber(seq)) {
      throw usage("dure channel read needs the number of one message after the channel.");
    }
    return { ...parsed, channel, seq: Number(seq) };
  }
  const [channel, ...words] = positional;
  const text = words.join(" ");
  if (!channel) throw usage("Name the channel to post in.");
  if (!text.trim()) throw usage("Write what to post.");
  const replyTo = options["reply-to"];
  if (replyTo !== undefined && !messageNumber(replyTo)) {
    throw usage("--reply-to needs the number of a message.");
  }
  const mentions = options.mention ?? [];
  if (mentions.some((name) => !name.trim())) throw usage("--mention needs an agent's name.");
  const requestId = options["request-id"];
  if (requestId !== undefined && !REQUEST_ID.test(requestId)) {
    throw usage("--request-id takes up to 128 letters, digits and . _ : -, starting with a letter or digit.");
  }
  return {
    ...parsed,
    channel,
    text,
    ...(replyTo === undefined ? {} : { replyTo: Number(replyTo) }),
    ...(mentions.length === 0 ? {} : { mentions }),
    ...(requestId === undefined ? {} : { requestId }),
  };
}

/** Whether `text` is the number of a message: 1 or more. */
function messageNumber(text) {
  return /^\d+$/u.test(text) && Number(text) >= 1 && Number.isSafeInteger(Number(text));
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
    loadRegistry = () => ({ agents: [] }),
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
    // Which agents of this backend are in, by their IDs and principals. The
    // person's own question: it names no speaker.
    const agentsIn = async (asked) => {
      const body = { schemaVersion: 1, agents: [], principals: [], ...asked };
      const request = { operation: "team.personal_agents", body, requiredCapabilities: [TEAM_CAPABILITY] };
      const answer = (await requestBackend(backend.profile, request, backend.transportOptions)).result;
      return Array.isArray(answer?.agents) ? answer.agents : [];
    };
    if (command.action === "unanswered") {
      const found = await unansweredByAgent(async query => decided(await ask(query)));
      if (found.refused) return refused(found.refused, command, { output, errorOutput });
      output(command.json ? JSON.stringify(found) : unansweredText(found));
      return 0;
    }
    if (command.action === "list") {
      const listed = await channels(ask, !!speaker);
      if (listed.refused) return refused(listed.refused, command, { output, errorOutput });
      if (command.json) output(JSON.stringify({ channels: listed.items.map(channelJson) }));
      else output(listText(listed.items));
      return 0;
    }
    const found = await findChannel(ask, command.channel, !!speaker);
    if (found.refused) return refused(found.refused, command, { output, errorOutput });
    if (!found.conversation) {
      return refused(
        { code: "channel_unknown", message: `No channel ${command.channel} is yours to read. dure channel list shows them.` },
        command,
        { output, errorOutput },
      );
    }
    if (command.action === "read") {
      const asked = async (query) => decided(await ask(query));
      if (command.last !== undefined) {
        const result = await asked({ read: "messages", conversation: found.conversation.id, range: "latest", limit: command.last });
        if (result.refused) return refused(result.refused, command, { output, errorOutput });
        const page = { ...result.done, messages: messagesWithReceipts(result.done) };
        const names = await authorNames(page.messages, { agentsIn, loadRegistry, speaker, backend, requestBackend });
        if (command.json) output(JSON.stringify({ channel: channelJson({ conversation: found.conversation }), ...page }));
        else output(recentText(found.conversation, page, names.nameOf));
        const last = page.messages.at(-1)?.seq;
        if (last !== undefined) {
          const marked = decided(await run({ do: "mark_read", conversation: found.conversation.id, seq: last }));
          if (marked.refused) return refused(marked.refused, command, { output, errorOutput });
        }
        return 0;
      }
      const thread = await readThread(asked, found.conversation.id, command.seq);
      if (thread.refused) return refused(thread.refused, command, { output, errorOutput });
      const channelName = found.conversation.name ?? found.conversation.id;
      if (thread.missing) {
        return refused(
          { code: "message_unknown", message: `There is no message ${command.seq} in #${channelName}.` },
          command,
          { output, errorOutput },
        );
      }
      const names = await authorNames(thread.messages, { agentsIn, loadRegistry, speaker, backend, requestBackend });
      if (command.json) {
        output(JSON.stringify({
          channel: channelJson({ conversation: found.conversation }),
          ...threadJson(thread, names.nameOf, names.agentOf),
        }));
      } else {
        // Text names an agent the app doesn't list by its short ID; --json keeps it whole.
        output(threadText(channelName, thread, (principal) => nameOrShortId(names.nameOf(principal), names.agentOf(principal))));
      }
      // Read, so the mention it was is answered for the speaker.
      const marked = decided(await run({ do: "mark_read", conversation: found.conversation.id, seq: command.seq }));
      if (marked.refused) return refused(marked.refused, command, { output, errorOutput });
      return 0;
    }
    const named = await mentioned(command.mentions ?? [], { agentsIn, loadRegistry, backend, requestBackend });
    if (named.refused) return refused(named.refused, command, { output, errorOutput });
    sent = true;
    const posted = await run({
      do: "post",
      conversation: found.conversation.id,
      ...(command.replyTo === undefined ? {} : { thread: command.replyTo }),
      body: command.text,
      ...(named.principals.length === 0 ? {} : { mentions: named.principals }),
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

/** The principals of the agents `names` name, found as every dure command
 * finds an agent, or why not. Nothing is posted when one isn't found. */
async function mentioned(names, { agentsIn, loadRegistry, backend, requestBackend }) {
  if (names.length === 0) return { principals: [] };
  const registry = await listedNow({ registry: loadRegistry(), backend, requestBackend });
  const chosen = [];
  for (const name of names) {
    const matches = matchingAgents(registry, name);
    if (matches.length === 0) {
      return { refused: { code: "agent_unknown", message: `No agent ${name}. dure ls lists them.` } };
    }
    if (matches.length > 1) {
      return {
        refused: {
          code: "agent_ambiguous",
          message: `${name} names ${matches.length} agents. Name one as project/name, or by its ID.`,
        },
      };
    }
    if (listedWord(matches[0], name) && unconfirmedNameBackend(registry, { agent: matches[0], backend })) {
      return {
        refused: {
          code: "agent_list_incomplete",
          message: `Couldn't confirm which agent is named "${name}". Use its ID (${matches[0].id}).`,
        },
      };
    }
    chosen.push({ name, agentId: matches[0].id });
  }
  const agents = [...new Set(chosen.map(({ agentId }) => agentId))];
  const found = new Map((await agentsIn({ agents })).map((agent) => [agent.agentId, agent.principal]));
  const outside = chosen.find(({ agentId }) => !found.has(agentId));
  if (outside) {
    return {
      refused: {
        code: "agent_not_added",
        message: `${outside.name} is not in your personal workspace. Add it in the app's Channels view.`,
      },
    };
  }
  return { principals: [...new Set(chosen.map(({ agentId }) => found.get(agentId)))] };
}

/** Who wrote each message, by name: the backend's kept name, else the app's
 * list, and the person as "you", or "the user" to an agent. */
async function authorNames(messages, { agentsIn, loadRegistry, speaker, backend, requestBackend }) {
  const principals = [...new Set(messages.map((message) => message.author))];
  const agents = new Map((await agentsIn({ principals })).map((agent) => [agent.principal, agent.agentId]));
  const agentIds = [...new Set(agents.values())];
  const [listed, kept] = agentIds.length > 0
    ? [loadRegistry().agents ?? [], (await readAgentNames(backend, agentIds, { requestBackend }))?.names ?? null]
    : [[], null];
  const agentOf = (principal) => agents.get(principal);
  const nameOf = (principal) => {
    const agentId = agents.get(principal);
    if (agentId === undefined) return speaker ? "the user" : "you";
    if (kept?.has(agentId)) return kept.get(agentId);
    const agent = listed.find((it) => it.id === agentId);
    return agent ? agentDisplayName(agent) : agentId;
  };
  return { nameOf, agentOf };
}

/** The agents a post named and didn't reach, and the limits that stopped it. */
function missedText(notDelivered) {
  if (notDelivered.length === 0) return "";
  const limits = [...new Set(notDelivered.map((missed) => missed.limit))].join(", ");
  const agents = notDelivered.length === 1 ? "1 agent it names was" : `${notDelivered.length} agents it names were`;
  return ` ${agents} not reached: a limit stopped it (${limits}).`;
}

/** Every channel the speaker reads, page by page, or why not. */
async function channels(ask, ownDirect = false) {
  const items = [];
  let after;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const answer = decided(
      await ask({ read: "conversations", limit: PAGE, ...(after === undefined ? {} : { after }) }),
    );
    if (answer.refused) return answer;
    const listed = answer.done;
    items.push(...listed.items.filter((item) => item.conversation?.kind === "channel"
      || (ownDirect && item.conversation?.kind === "dm")));
    if (!listed.next) break;
    after = listed.next;
  }
  return { items };
}

/** The channel `named` names: by its id, or else by its name. */
async function findChannel(ask, named, ownDirect) {
  const listed = await channels(ask, ownDirect);
  if (listed.refused) return listed;
  const conversations = listed.items.map((item) => item.conversation);
  const byId = conversations.find((conversation) => conversation.id === named);
  if (byId) return { conversation: byId };
  const name = named.startsWith("#") ? named.slice(1) : named;
  return { conversation: conversations.find((conversation) => conversation.name === name) };
}

/** What the backend's answer came to: what was done, or a refusal. */
export function decided(result) {
  if (result?.refused) {
    return { refused: { code: result.refused.refused, why: result.refused.why } };
  }
  if (result?.refusedAtHome) return { refused: { code: result.refusedAtHome, atHome: true } };
  return { done: result?.answer?.with ?? result?.reply };
}

function channelJson({ conversation, unread }) {
  return {
    id: conversation.id,
    ...(conversation.kind === "dm" ? { kind: "dm" } : {}),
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
      const name = conversation.kind === "dm" ? `The person  ${conversation.id}` : `#${conversation.name ?? conversation.id}`;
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
    case "mention_outside":
      return "An agent it names is not in that channel. Add it there in the app's Channels view.";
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
      return "Your personal workspace is off on this backend. Turn it on in the app's Settings.";
    case "team_agent_unknown":
      return "This shell says it runs an agent this backend doesn't have, so nothing was sent.";
    case "team_not_hosted":
      return "This backend isn't the one that serves your personal workspace right now. Try again in a moment.";
    default:
      return `Could not reach your personal workspace: ${message} (${remoteCode ?? code}).`;
  }
}
