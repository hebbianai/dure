// Stand-in models for the account-switch acceptance run (#2675): Claude's
// Messages API behind signed-in stand-in logins, and Codex's Responses API
// with an API key per account, so every request says which account sent it.
// The case's agent is scripted by switch-acceptance-agent.mjs; every other
// agent (its manager, its child) gets one short answer.
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import http from "node:http";
import { startClaudeLoginStandin } from "./claude-login-standin.mjs";
import { replyClaudeLimit, replyClaudeMessage } from "./claude-messages-reply.mjs";
import { replyCodexResponse } from "./codex-responses-reply.mjs";
import { INBOX_READ_TOOL, nextStep } from "./switch-acceptance-agent.mjs";

/** The longest the first turn's end waits for the driver. */
const MAX_HOLD_MS = 180_000;

const SYSTEM_REMINDER = /^\s*<system-reminder>/u;
/** Claude Code tells the agent of a finished background task inside a reminder. */
const TASK_NOTICE = "<task-notification>";

/** What one step is, for the case's record. */
function stepKind(step, marks) {
  if (step.inbox) return step.inbox.through === undefined ? "read inbox" : "acknowledge inbox";
  if (step.shell) {
    if (step.shell.command.includes(marks.start)) return "start job";
    return step.shell.command.startsWith("sleep") ? "wait for job" : "read job";
  }
  if (step.hold) return "end first turn";
  return step.say.includes(marks.done) ? "finish" : "wait";
}

/** The scripted agent's record: its steps, which account served each, how
 * often its task and message had reached it, and its held first turn. */
export class ScriptedAgent {
  /** `onStep` hears each step as it is taken. With `limit` (`{ account,
   * after }`), that account is at its usage limit once `after()` is true. */
  constructor({ marks, commands, polls, limit = null, onStep = () => {} }) {
    Object.assign(this, { marks, commands, polls, limit, onStep });
    this.steps = [];
    this.watchers = new Set();
    this.released = false;
    this.releaseHold = () => {};
  }

  /** The next step for a request `account` sent with `conversation`, and
   * its record for `settle`: null for an agent without the task. */
  decide(conversation, account) {
    const step = nextStep(conversation, this);
    return { step, record: this.#record(conversation, account, stepKind(step, this.marks)) };
  }

  /** Whether `account` is at its usage limit now. */
  limited(account) {
    return this.limit?.account === account && this.limit.after();
  }

  /** Keeps a request that `account`'s usage limit refused. */
  refused(conversation, account) {
    const record = this.#record(conversation, account, "limit");
    if (record) this.settle(record);
  }

  #record(conversation, account, kind) {
    if (!conversation.some((entry) => entry.from === "person" && entry.text.includes(this.marks.task))) return null;
    const acknowledging = (entry) => entry.call?.input?.acknowledgement !== undefined;
    const reads = {
      task: conversation.filter((entry) => entry.from === "person" && entry.text.includes(this.marks.task)).length,
      message: conversation.filter((entry) => entry.from !== "agent" && !acknowledging(entry) &&
        entry.text.includes(this.marks.message)).length,
    };
    return { at: Date.now(), account, kind, reads };
  }

  /** Keeps `record` with what the provider made of its step. */
  settle(record, change) {
    this.steps.push(Object.assign(record, change));
    this.onStep(record);
    for (const watcher of this.watchers) watcher();
  }

  /** Resolves when the first turn's end may be sent. */
  hold() {
    if (this.released) return Promise.resolve();
    return new Promise((resolve) => {
      const timer = setTimeout(resolve, MAX_HOLD_MS);
      const previous = this.releaseHold;
      this.releaseHold = () => {
        previous();
        clearTimeout(timer);
        resolve();
      };
    });
  }

  release() {
    this.released = true;
    this.releaseHold();
  }

  /** The first step `match` accepts, once it is taken; null after `timeoutMs`. */
  async step(match, timeoutMs) {
    const found = () => this.steps.find(match) ?? null;
    if (found() || timeoutMs <= 0) return found();
    return new Promise((resolve) => {
      const watcher = () => {
        if (!found()) return;
        finish(found());
      };
      const timer = setTimeout(() => finish(null), timeoutMs);
      const finish = (value) => {
        clearTimeout(timer);
        this.watchers.delete(watcher);
        resolve(value);
      };
      this.watchers.add(watcher);
    });
  }
}

const inboxInput = (step, marks) => step.inbox.through === undefined
  ? { includeInteractions: true }
  : { acknowledgement: { through: step.inbox.through, idempotencyKey: `qa-ack-${marks.task}-${step.inbox.through}` } };

const textOf = (content) => typeof content === "string"
  ? content
  : (content ?? []).map((block) => block.text ?? (block.type === "image" ? "" : JSON.stringify(block))).join("");

/** A Messages request's conversation as the scripted agent reads it. Claude
 * Code's own reminders are left out, except the one that says a background
 * task ended: that one is the agent's input. So is the context it sends as a
 * `system` message, as a resumed session's hook context comes (2.1.351). */
export function claudeConversation(body) {
  const calls = new Map();
  const entries = [];
  for (const message of body.messages ?? []) {
    if (message.role === "system") continue;
    const blocks = typeof message.content === "string" ? [{ type: "text", text: message.content }] : message.content ?? [];
    for (const block of blocks) {
      if (block.type === "text" && (!SYSTEM_REMINDER.test(block.text) || block.text.includes(TASK_NOTICE))) {
        entries.push({ from: message.role === "user" ? "person" : "agent", text: block.text });
      } else if (block.type === "tool_use") {
        const call = { name: block.name, input: block.input ?? {} };
        calls.set(block.id, call);
        entries.push({ from: "agent", text: JSON.stringify(call.input), call });
      } else if (block.type === "tool_result") {
        entries.push({ from: "tool", text: textOf(block.content), call: calls.get(block.tool_use_id) });
      }
    }
  }
  return entries;
}

/** A Responses request's conversation as the scripted agent reads it. */
export function codexConversation(body) {
  const calls = new Map();
  const entries = [];
  const parse = (text) => {
    try {
      return JSON.parse(text);
    } catch {
      return { text };
    }
  };
  for (const item of Array.isArray(body.input) ? body.input : []) {
    if (item.type === "message" && (item.role === "user" || item.role === "assistant")) {
      entries.push({ from: item.role === "user" ? "person" : "agent", text: textOf(item.content) });
    } else if (item.type === "function_call" || item.type === "custom_tool_call") {
      const raw = item.arguments ?? item.input ?? "";
      const call = { name: item.name, input: parse(raw) };
      calls.set(item.call_id, call);
      entries.push({ from: "agent", text: raw, call });
    } else if (item.type === "function_call_output" || item.type === "custom_tool_call_output") {
      entries.push({ from: "tool", text: textOf(item.output?.content ?? item.output), call: calls.get(item.call_id) });
    }
  }
  return entries;
}

const toolNamed = (tools, name) => tools.find((tool) => typeof tool.name === "string" && tool.name.endsWith(name))?.name;

/** Claude Code's name for the inbox tool of Dure's MCP server. */
const CLAUDE_INBOX_TOOL = `mcp__dure-orchestration__${INBOX_READ_TOOL}`;

/** The Claude tool call for `step`, or null when the request offers no such
 * tool. Claude Code offers MCP tools only once ToolSearch has loaded them. */
export function claudeCall(step, tools, marks, conversation) {
  // The inbox tool, or `step.tool`, any other tool by its own name.
  const wanted = step.inbox ? { name: CLAUDE_INBOX_TOOL, input: inboxInput(step, marks), kind: "load inbox tool" }
    : step.tool && { ...step.tool, kind: `load ${step.tool.name}` };
  if (wanted) {
    const { name, input, kind } = wanted;
    const offered = toolNamed(tools, step.inbox ? INBOX_READ_TOOL : name);
    if (offered) return { name: offered, input };
    if (!toolNamed(tools, "ToolSearch")) return null;
    const loaded = conversation.at(-1)?.from === "tool" && conversation.at(-1).call?.name === "ToolSearch";
    return loaded ? { name, input } : { name: "ToolSearch", input: { query: `select:${name}`, max_results: 1 }, kind };
  }
  return toolNamed(tools, "Bash") === "Bash"
    ? { name: "Bash", input: { command: step.shell.command, description: "QA job", run_in_background: step.shell.background } }
    : null;
}

/** The offered tool whose name ends with `name`, with the namespace it sits
 * in: Codex offers each MCP server's tools inside a namespace tool. */
function namespacedTool(tools, name) {
  for (const tool of tools) {
    if (tool.type === "namespace") {
      const inner = (tool.tools ?? []).find((each) => typeof each.name === "string" && each.name.endsWith(name));
      if (inner) return { name: inner.name, namespace: tool.name };
    } else if (typeof tool.name === "string" && tool.name.endsWith(name)) {
      return { name: tool.name };
    }
  }
  return null;
}

/** The Codex tool call for `step`, its shell as this Codex offers one, or
 * null when the request offers no such tool. */
export function codexCall(step, tools, marks) {
  if (step.inbox) {
    const tool = namespacedTool(tools, INBOX_READ_TOOL);
    return tool ? { ...tool, input: inboxInput(step, marks) } : null;
  }
  const command = step.shell.command;
  const offered = new Set(tools.map((tool) => tool.name));
  if (offered.has("shell_command")) return { name: "shell_command", input: { command, timeout_ms: 120_000 } };
  if (offered.has("exec_command")) return { name: "exec_command", input: { cmd: command, yield_time_ms: 30_000 } };
  if (offered.has("shell")) return { name: "shell", input: { command: ["bash", "-lc", command], timeout_ms: 120_000 } };
  return null;
}

/** Decides one main request and holds the first turn's end. A step the
 * request offers no tool for ends the turn saying so. */
async function scriptedReply(agent, conversation, account, tools, callFor) {
  const { step, record } = agent.decide(conversation, account);
  const { kind, ...call } = step.say === undefined ? callFor(step, tools, agent.marks, conversation) ?? {} : {};
  const missing = step.say === undefined && !call.name ? (step.inbox ? INBOX_READ_TOOL : step.tool?.name ?? "a shell tool") : null;
  if (record) {
    agent.settle(record, missing ? { kind: `no ${missing}`, offered: tools.map((tool) => tool.name ?? tool.type) } : kind ? { kind } : {});
  }
  if (step.hold) await agent.hold();
  if (step.say !== undefined) return { text: step.say };
  return missing ? { text: `I have no ${missing}.` } : { call };
}

/** The connection breaks once the answer began. */
function cutOff(response) {
  response.writeHead(200, { "content-type": "text/event-stream" });
  response.write(": the answer began\n\n");
  setTimeout(() => response.destroy(), 200);
}

/** Claude's Messages API for logins `names` (signed in by the driver). */
export async function startClaudeModel({ root, agent }) {
  const standin = await startClaudeLoginStandin({
    root,
    // The check real logins have: a conversation resumed under another login
    // first asks whose it is (#1348).
    features: { tengu_serene_hammock: true },
    lost: () => agent.lost?.() ?? false,
    async answer(body, login, response) {
      const tools = body.tools ?? [];
      if (agent.lost?.(claudeConversation(body))) return cutOff(response);
      // A login at its limit refuses every request, the agent's and the
      // others'; only a turn's own request, the one with tools, is a step.
      if (agent.limited(login)) {
        if (tools.length > 0) agent.refused(claudeConversation(body), login);
        return replyClaudeLimit(response);
      }
      const reply = tools.length > 0
        ? await scriptedReply(agent, claudeConversation(body), login, tools, claudeCall)
        : { text: "Noted." };
      const id = `msg_${randomUUID()}`;
      const content = reply.call
        ? [{ type: "tool_use", id: `toolu_${randomUUID().replaceAll("-", "")}`, ...reply.call }]
        : [{ type: "text", text: reply.text }];
      const stop = reply.call ? "tool_use" : "end_turn";
      if (body.stream) return replyClaudeMessage(response, body.model, content, stop, id);
      response.writeHead(200, { "content-type": "application/json" });
      return response.end(JSON.stringify({ id, type: "message", role: "assistant", model: body.model, content,
        stop_reason: stop, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } }));
    },
  });
  // An agent that loses its connection has Dure ask whether the host answers.
  const trusted = agent.lost ? { SSL_CERT_FILE: standin.environment.NODE_EXTRA_CA_CERTS } : {};
  return { environment: { ...standin.environment, ...trusted }, signIn: standin.signIn, close: () => standin.close() };
}

function replyCodex(response, reply) {
  const item = reply.call
    ? { type: "function_call", id: `fc_${randomUUID()}`, call_id: `call_${randomUUID()}`, name: reply.call.name,
      ...(reply.call.namespace ? { namespace: reply.call.namespace } : {}), arguments: JSON.stringify(reply.call.input), status: "completed" }
    : { type: "message", id: `msg_${randomUUID()}`, role: "assistant", status: "completed",
      content: [{ type: "output_text", text: reply.text, annotations: [] }] };
  replyCodexResponse(response, item, `resp_${randomUUID()}`);
}

/** Codex's Responses API at one address for all accounts; each account
 * signs in with its own API key (`apiKey(account)`). */
export async function startCodexModel({ agent }) {
  const server = http.createServer(async (request, response) => {
    let raw = "";
    for await (const chunk of request) raw += chunk;
    const rest = request.url.match(/^\/v1(\/.*)$/u)?.[1];
    // Dure shares the person's Codex settings, this address among them, with
    // every account; the account's own API key says which one asks.
    const account = String(request.headers.authorization ?? "").match(/^Bearer sk-qa-([a-z]+)$/u)?.[1] ?? "unknown";
    if (request.method !== "POST" && agent.lost?.()) return response.destroy();
    if (request.method === "GET" && rest?.startsWith("/models")) {
      response.writeHead(200, { "content-type": "application/json" });
      return response.end(JSON.stringify({ object: "list", data: [] }));
    }
    if (request.method !== "POST" || !rest?.startsWith("/responses")) return response.writeHead(404).end();
    let body = {};
    try {
      body = JSON.parse(raw);
    } catch {
      return response.writeHead(400).end();
    }
    if (agent.lost?.(codexConversation(body))) return cutOff(response);
    const tools = body.tools ?? [];
    const reply = tools.length > 0
      ? await scriptedReply(agent, codexConversation(body), account, tools, codexCall)
      : { text: "Noted." };
    return replyCodex(response, reply);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    baseUrl: `http://127.0.0.1:${server.address().port}/v1`,
    apiKey: (account) => `sk-qa-${account}`,
    close: () => {
      server.close();
      server.closeAllConnections();
    },
  };
}
