import { AppControlClientError } from "./app-control-client.mjs";
import { boundedIdentity, humanReceiptIdentity, readCommandTail } from "./client-command-tail.mjs";
import { beginsWith, idBeginning, shortIds } from "./short-id.mjs";

const operations = {
  list: "List Work identities, sections and marks, including hidden rows",
  get: "Show the row's section and marks",
  pin: "Pin the agent in this app",
  unpin: "Remove the agent's pin",
  move: "Move to a section, creating it if needed",
  ungroup: "Take out of its section",
  read: "Mark the current messages as read",
  unread: "Mark the conversation as unread on this computer",
  hide: "Hide until the next message or request for attention",
  restore: "Show a hidden conversation again",
};

export const CLIENT_WORK_COMMANDS = {
  command: "dure client work",
  title: "dure client work — organize the connected app's Work list",
  rows: Object.entries(operations).map(([name, summary]) => ({
    name,
    usage: [`dure client work ${name}${name === "list" ? "" : " <id>"}${name === "move" ? " --section NAME" : ""} [--profile ID] [--json]`],
    summary: [summary],
  })),
  notes: [{
    text: "Use a conversation or agent ID, or a unique beginning of at least six characters. Use --profile for the same ID on two backends. Sections organize the list on this computer. Moving a row leaves its project and runtime in place.",
  }],
};

export function parseClientWork(action, tail) {
  const values = new Map([["--profile", "profile"]]);
  if (action === "move") values.set("--section", "section");
  const { target, options } = readCommandTail(tail, {
    values, flags: new Map([["--json", "json"]]), optionLabel: "client work", maxTargets: action === "list" ? 0 : 1,
  });
  const body = { schemaVersion: 1, operation: action };
  if (action !== "list") body.id = boundedIdentity(target, "conversation or agent ID");
  if (options.profile !== undefined) body.profile = boundedIdentity(options.profile, "backend profile ID");
  if (action === "move") body.section = boundedIdentity(options.section, "section name", 80);
  return { help: false, domain: "work", action, path: "/work/list", body };
}

export function confirmedWorkRows(work, command) {
  const safeId = (id) => !!humanReceiptIdentity(id);
  const { id, profile } = command.body;
  const beginning = idBeginning(id);
  if (work?.schemaVersion !== 1 || work.operation !== command.action || !Array.isArray(work.rows)
    || (command.action !== "list" && work.rows.length !== 1)
    || !work.rows.every((row) => safeId(row?.profile)
      && (!profile || row.profile === profile)
      && (!id || [row.agentId, row.conversationId].some((value) => value === id || beginsWith(value, beginning)))
      && (safeId(row.agentId) || safeId(row.conversationId))
      && (row.agentId === undefined || safeId(row.agentId))
      && (row.conversationId === undefined || safeId(row.conversationId))
      && (row.section === undefined || safeId(row.section))
      && typeof row.pinned === "boolean" && typeof row.hidden === "boolean" && typeof row.unread === "boolean")) {
    throw new AppControlClientError("client_response_invalid", "Inspect the Work list before trying again.");
  }
  return work;
}

export function formatWorkRows({ rows }) {
  const show = shortIds(rows.flatMap(({ agentId, conversationId }) => [agentId, conversationId].filter(Boolean)));
  return rows.map((row) => [
    row.profile, row.agentId && `agent ${show(row.agentId)}`, row.conversationId && `conversation ${show(row.conversationId)}`,
    row.section ?? "Ungrouped", row.pinned && "pinned", row.unread ? "unread" : "read", row.hidden && "hidden",
  ].filter(Boolean).join(" · ")).join("\n") || "No Work conversations.";
}
