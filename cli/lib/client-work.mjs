import { AppControlClientError } from "./app-control-client.mjs";
import { boundedIdentity, humanReceiptIdentity, invalidRequest, readCommandTail } from "./client-command-tail.mjs";
import { beginsWith, idBeginning, shortIds } from "./short-id.mjs";

const changes = new Map([
  ["--pin", "pin"], ["--no-pin", "unpin"], ["--ungroup", "ungroup"],
  ["--read", "read"], ["--unread", "unread"], ["--hide", "hide"], ["--show", "restore"],
]);

export const CLIENT_WORK_COMMANDS = {
  command: "dure client work",
  title: "dure client work — organize the connected app's Work list",
  rows: [
    { name: "list", usage: ["dure client work list [--profile ID] [--json]"], summary: ["List Work identities, sections and marks under the list's groups, including hidden rows"] },
    { name: "get", usage: ["dure client work get <id> [--profile ID] [--json]"], summary: ["Show the row's section and marks"] },
    { name: "set", usage: ["dure client work set <id> <change> [--profile ID] [--json]"], summary: [
      "Choose one change: --pin, --no-pin, --section NAME, --ungroup, --read, --unread, --hide or --show",
    ] },
  ],
  notes: [
    { text: "Use a conversation or agent ID, or a unique beginning of at least six characters. Use --profile for the same ID on two backends." },
    { text: "Sections, pins, unread reminders and hiding are local to this computer. New messages and requests bring hidden rows back. --read marks the conversation read on its host." },
  ],
};

export function parseClientWork(action, tail) {
  const values = new Map([["--profile", "profile"]]);
  const flags = new Map([["--json", "json"]]);
  if (action === "set") {
    values.set("--section", "move");
    for (const [flag, operation] of changes) flags.set(flag, operation);
  }
  const { target, options } = readCommandTail(tail, {
    values, flags, optionLabel: "client work", maxTargets: action === "list" ? 0 : 1,
  });
  const body = { schemaVersion: 1, operation: action };
  if (action !== "list") body.id = boundedIdentity(target, "conversation or agent ID");
  if (options.profile !== undefined) body.profile = boundedIdentity(options.profile, "backend profile ID");
  if (action === "set") {
    const selected = ["move", ...changes.values()].filter((operation) => options[operation] !== undefined);
    if (selected.length !== 1) throw invalidRequest("Choose one change. See dure client work set --help.");
    body.operation = selected[0];
    if (body.operation === "move") body.section = boundedIdentity(options.move, "section name", 80);
  }
  return { help: false, domain: "work", action, path: "/work/list", body };
}

/** Where the app says a row stands in its list. A kind this CLI doesn't know
 * is kept and printed under no heading; a name is text for the terminal. */
function validPlace(place) {
  return place !== null && typeof place === "object" && typeof place.kind === "string"
    && !!humanReceiptIdentity(place.kind)
    && (place.name === undefined || !!humanReceiptIdentity(place.name));
}

export function confirmedWorkRows(work, command) {
  const safeId = (id) => !!humanReceiptIdentity(id);
  const { id, profile } = command.body;
  const beginning = idBeginning(id);
  if (work?.schemaVersion !== 1 || work.operation !== command.body.operation || !Array.isArray(work.rows)
    || (command.action !== "list" && work.rows.length !== 1)
    || !work.rows.every((row) => safeId(row?.profile)
      && (!profile || row.profile === profile)
      && (!id || [row.agentId, row.conversationId].some((value) => value === id || beginsWith(value, beginning)))
      && (safeId(row.agentId) || safeId(row.conversationId))
      && (row.agentId === undefined || safeId(row.agentId))
      && (row.conversationId === undefined || safeId(row.conversationId))
      && (row.section === undefined || safeId(row.section))
      && (row.place === undefined || validPlace(row.place))
      && typeof row.pinned === "boolean" && typeof row.hidden === "boolean" && typeof row.unread === "boolean")) {
    throw new AppControlClientError("client_response_invalid", "Inspect the Work list before trying again.");
  }
  return work;
}

/** The heading a row stands under in the app's list, in the CLI's words. */
function placeHeading({ kind, name }) {
  if ((kind === "section" || kind === "project") && name) return name;
  return { waiting: "Waiting for you", other: "Other", not_shown: "Not in the list" }[kind];
}

/** The rows as the app orders them. Where it says each row's place (a list
 * from an app that groups its Work list), a heading stands over each group's
 * rows, as in the app. */
export function formatWorkRows({ rows }) {
  const show = shortIds(rows.flatMap(({ agentId, conversationId }) => [agentId, conversationId].filter(Boolean)));
  const lines = [];
  let over;
  for (const row of rows) {
    const heading = row.place && placeHeading(row.place);
    // A section and a project of one name are two groups.
    const group = heading && `${row.place.kind}\n${heading}`;
    if (group !== over) {
      over = group;
      if (heading) lines.push(heading);
    }
    const line = [
      row.profile, row.agentId && `agent ${show(row.agentId)}`, row.conversationId && `conversation ${show(row.conversationId)}`,
      row.section ?? "Ungrouped", row.pinned && "pinned", row.unread ? "unread" : "read", row.hidden && "hidden",
    ].filter(Boolean).join(" · ");
    lines.push(heading ? `  ${line}` : line);
  }
  return lines.join("\n") || "No Work conversations.";
}
