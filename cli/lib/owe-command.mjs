import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { parseCommitmentDue } from "./due-time.mjs";
import { missingOptionValue } from "./option-value.mjs";

const COMMITMENTS_CAPABILITY = "commitments.v1";

const OWE_HELP = `dure owe — durable commitments ledger for agents and people

  dure owe add --to <person-or-agent> (--due <time> | --in <duration>)
               [--by <owner>] [--idempotency-key <key>] [--backend ID] [--json] [--] <text...>
  dure owe [list] [--by <owner>] [--to <counterpart>] [--all]
                  [--status open|done|cancelled|all] [--backend ID] [--json]
  dure owes [--by <owner>] [--to <counterpart>] [--all]
            [--status open|done|cancelled|all] [--backend ID] [--json]
  dure owe show <id> [--backend ID] [--json]
  dure owe move <id> (--due <time> | --in <duration>) [--note <text> | <note...>]
                [--backend ID] [--json]
  dure owe done <id> [--note <text> | <note...>] [--backend ID] [--json]
  dure owe cancel <id> [--note <text> | <note...>] [--backend ID] [--json]

Commitments live in the Dure backend keyed by durable agent identity, so they
survive context compaction, restarts, handovers, provider moves, and account
switches. When an agent's open commitment comes due, Dure wakes that agent.

Inside an agent session, \`dure owe\` / \`dure owe list\` defaults to open
commitments owed by you or owed to you, ordered by due time. Outside a session,
it lists all open commitments on the backend.

Time formats for --due:
  09:00                     Next occurrence of that local clock time
  "Jan 3 12:00"             Month, day, and local time (current or next year)
  "2027-01-03 12:00"        Local date and time
  "tomorrow 09:00"          Today or tomorrow at local time
  2027-01-03T12:00+09:00    ISO 8601 date and time with zone (or Z)
  +2h                       Relative duration (same as --in 2h)

Durations for --in: 30m, 2h, 1h30m, 1d.`;

function usage(message) {
  return new Error(`${message}\n\n${OWE_HELP}`);
}

const SUBCOMMANDS = new Set(["add", "list", "show", "move", "done", "cancel"]);
const VALUE_FLAGS = new Set([
  "--to",
  "--due",
  "--in",
  "--by",
  "--owner",
  "--status",
  "--note",
  "--idempotency-key",
  "--backend",
]);

/** Parses `dure owe ...` or `dure owes ...`. */
export function parseOweCommand(command, args) {
  if (args.length > 0 && ["--help", "-h", "help"].includes(args[0])) {
    return { action: "help" };
  }
  let action;
  let rest;
  if (command === "owes") {
    action = "list";
    rest = args;
  } else if (args.length === 0 || args[0].startsWith("-")) {
    action = "list";
    rest = args;
  } else if (SUBCOMMANDS.has(args[0])) {
    action = args[0];
    rest = args.slice(1);
  } else {
    throw usage(`Unknown subcommand "${args[0]}". Use add, list, show, move, done or cancel.`);
  }

  const options = { positional: [] };
  let afterSeparator = false;
  for (let index = 0; index < rest.length; index += 1) {
    const arg = rest[index];
    if (afterSeparator) {
      options.positional.push(arg);
      continue;
    }
    if (arg === "--") {
      afterSeparator = true;
      continue;
    }
    if (arg === "--help" || arg === "-h") {
      return { action: "help" };
    }
    if (VALUE_FLAGS.has(arg)) {
      const value = rest[index + 1];
      if (value === undefined) throw new Error(missingOptionValue(arg));
      if (arg !== "--note" && value.startsWith("--")) {
        throw usage(`${arg} needs a value.`);
      }
      const key = arg === "--owner" ? "by" : arg.slice(2);
      if (Object.hasOwn(options, key)) throw usage(`${arg} was given twice.`);
      options[key] = value;
      index += 1;
      continue;
    }
    if (arg === "--all" || arg === "--json") {
      options[arg.slice(2)] = true;
      continue;
    }
    if (arg.startsWith("--")) {
      throw usage(`Unknown option ${arg}.`);
    }
    options.positional.push(arg);
  }

  const forbid = (keys, label) => {
    for (const key of keys) {
      if (options[key] !== undefined) {
        throw usage(`--${key} is not valid with dure owe ${label}.`);
      }
    }
  };

  if (action === "list") {
    forbid(["due", "in", "note", "idempotency-key"], "list");
    if (options.positional.length > 0) {
      throw usage(`Unexpected argument "${options.positional[0]}" for dure owe list.`);
    }
    if (
      options.status !== undefined
      && !["open", "done", "cancelled", "canceled", "all"].includes(options.status.trim().toLowerCase())
    ) {
      throw usage("--status must be open, done, cancelled or all.");
    }
    return { action, ...options };
  }

  if (action === "add") {
    forbid(["all", "status", "note"], "add");
    if (!options.to || !options.to.trim()) {
      throw usage("dure owe add requires --to <person-or-agent>.");
    }
    const text = options.positional.join(" ").trim();
    if (!text) {
      throw usage("dure owe add requires commitment text.");
    }
    return { action, ...options, text };
  }

  if (action === "show") {
    forbid(["to", "due", "in", "by", "all", "status", "note", "idempotency-key"], "show");
    if (options.positional.length !== 1 || !options.positional[0].trim()) {
      throw usage("dure owe show requires exactly one commitment ID.");
    }
    return { action, commitmentId: options.positional[0].trim(), ...options };
  }

  if (action === "move") {
    forbid(["to", "by", "all", "status", "idempotency-key"], "move");
    if (options.positional.length === 0 || !options.positional[0].trim()) {
      throw usage("dure owe move requires a commitment ID.");
    }
    const [commitmentId, ...noteParts] = options.positional;
    if (options.note !== undefined && noteParts.length > 0) {
      throw usage("Pass a move note with --note or as trailing text, not both.");
    }
    const note = options.note ?? (noteParts.length > 0 ? noteParts.join(" ").trim() : undefined);
    return { action, commitmentId: commitmentId.trim(), ...options, note };
  }

  // done | cancel
  forbid(["to", "due", "in", "by", "all", "status", "idempotency-key"], action);
  if (options.positional.length === 0 || !options.positional[0].trim()) {
    throw usage(`dure owe ${action} requires a commitment ID.`);
  }
  const [commitmentId, ...noteParts] = options.positional;
  if (options.note !== undefined && noteParts.length > 0) {
    throw usage(`Pass a ${action} note with --note or as trailing text, not both.`);
  }
  const note = options.note ?? (noteParts.length > 0 ? noteParts.join(" ").trim() : undefined);
  return { action, commitmentId: commitmentId.trim(), ...options, note };
}

function pad2(n) {
  return String(n).padStart(2, "0");
}

function formatLocalTime(ms) {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return String(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function formatIsoSafe(ms) {
  const d = new Date(ms);
  return Number.isNaN(d.getTime()) ? String(ms) : d.toISOString();
}

function formatRelativeDue(dueAtMs, nowMs) {
  const diff = dueAtMs - nowMs;
  const absSec = Math.floor(Math.abs(diff) / 1000);
  let span;
  if (absSec < 60) span = `${absSec}s`;
  else if (absSec < 3600) span = `${Math.floor(absSec / 60)}m`;
  else if (absSec < 86400) {
    const h = Math.floor(absSec / 3600);
    const m = Math.floor((absSec % 3600) / 60);
    span = m === 0 ? `${h}h` : `${h}h ${m}m`;
  } else {
    const days = Math.floor(absSec / 86400);
    const h = Math.floor((absSec % 86400) / 3600);
    span = h === 0 ? `${days}d` : `${days}d ${h}h`;
  }
  if (diff <= 0) {
    return absSec < 60 ? "due now" : `OVERDUE ${span}`;
  }
  return `in ${span}`;
}

function partyLabel(name, agentId, callerAgentId) {
  if (callerAgentId && agentId && agentId === callerAgentId) {
    return `${name} (you)`;
  }
  return name;
}

export function formatCommitmentList(result, nowMs) {
  const items = result.commitments ?? [];
  if (items.length === 0) {
    return "No open commitments.";
  }
  const caller = result.callerAgentId ?? null;
  const lines = [];
  for (const item of items) {
    const when = item.status === "open"
      ? `${formatLocalTime(item.dueAtMs)} (${formatRelativeDue(item.dueAtMs, nowMs)})`
      : `${formatLocalTime(item.dueAtMs)} [${item.status}]`;
    const owner = partyLabel(item.owner, item.ownerAgentId, caller);
    const counterpart = partyLabel(item.counterpart, item.counterpartAgentId, caller);
    lines.push(`${item.commitmentId}  ${when}  ${owner} -> ${counterpart}`);
    lines.push(`  ${item.text.replace(/\r?\n/gu, "\n  ")}`);
    if (item.note) {
      lines.push(`  note: ${item.note.replace(/\r?\n/gu, "\n        ")}`);
    }
  }
  if (result.complete === false) {
    lines.push(`Showing the first ${items.length} commitments; narrow with --by, --to or --status.`);
  }
  return lines.join("\n");
}

export function formatCommitmentShow(commitment, nowMs) {
  const lines = [
    `ID:          ${commitment.commitmentId}`,
    `Status:      ${commitment.status}`,
    `Owner:       ${commitment.owner}${commitment.ownerAgentId ? ` (${commitment.ownerAgentId})` : ""}`,
    `To:          ${commitment.counterpart} [${commitment.counterpartKind}]${commitment.counterpartAgentId ? ` (${commitment.counterpartAgentId})` : ""}`,
    `Due:         ${formatLocalTime(commitment.dueAtMs)} (${formatIsoSafe(commitment.dueAtMs)}${commitment.status === "open" ? `, ${formatRelativeDue(commitment.dueAtMs, nowMs)}` : ""})`,
    `Text:        ${commitment.text.replace(/\r?\n/gu, "\n             ")}`,
  ];
  if (commitment.note) {
    lines.push(`Note:        ${commitment.note.replace(/\r?\n/gu, "\n             ")}`);
  }
  lines.push(`Created:     ${formatLocalTime(commitment.createdAtMs)}`);
  if (commitment.closedAtMs != null) lines.push(`Closed:      ${formatLocalTime(commitment.closedAtMs)}`);
  if (commitment.wokenAtMs != null) {
    lines.push(`Wake:        ${commitment.wakeOutcome ?? "sent"} at ${formatLocalTime(commitment.wokenAtMs)}`);
  }
  return lines.join("\n");
}

function errorText(report, action, profile) {
  const { code, remoteCode, message, capability } = report.error;
  if (
    code === "backend_transport_capability_missing"
    || code === "backend_transport_profile_capability_missing"
  ) {
    return `This backend does not support commitments (${capability ?? COMMITMENTS_CAPABILITY}). ${backendUpdateAdvice(profile)}.`;
  }
  return `Could not ${action}: ${message} (${remoteCode ?? code}).`;
}

/** Runs `dure owe` or `dure owes` and returns the exit status. */
export async function runOweCommand(
  command,
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    environment = process.env,
    now = Date.now,
    output = (text) => process.stdout.write(`${text}\n`),
    errorOutput = (text) => process.stderr.write(`${text}\n`),
  },
) {
  const parsed = parseOweCommand(command, args);
  if (parsed.action === "help") {
    output(OWE_HELP);
    return 0;
  }

  const nowMs = now();
  const caller = callerClaim(environment);
  let operation;
  let body;

  if (parsed.action === "add") {
    const due = parseCommitmentDue({ due: parsed.due, in: parsed.in }, nowMs);
    if (due.usage) throw usage(due.usage);
    operation = "commitment.add";
    body = {
      schemaVersion: 1,
      to: parsed.to.trim(),
      dueAtMs: due.dueAtMs,
      text: parsed.text,
      ...(parsed.by !== undefined ? { owner: parsed.by.trim() } : {}),
      ...(parsed["idempotency-key"] !== undefined
        ? { idempotencyKey: parsed["idempotency-key"].trim() }
        : {}),
      ...(caller ? { caller } : {}),
    };
  } else if (parsed.action === "list") {
    operation = "commitment.list";
    body = {
      schemaVersion: 1,
      ...(parsed.status !== undefined ? { status: parsed.status.trim().toLowerCase() } : {}),
      ...(parsed.by !== undefined ? { owner: parsed.by.trim() } : {}),
      ...(parsed.to !== undefined ? { to: parsed.to.trim() } : {}),
      ...(parsed.all ? { all: true } : {}),
      ...(caller ? { caller } : {}),
    };
  } else if (parsed.action === "show") {
    operation = "commitment.show";
    body = { schemaVersion: 1, commitmentId: parsed.commitmentId };
  } else if (parsed.action === "move") {
    const due = parseCommitmentDue({ due: parsed.due, in: parsed.in }, nowMs);
    if (due.usage) throw usage(due.usage);
    operation = "commitment.move";
    body = {
      schemaVersion: 1,
      commitmentId: parsed.commitmentId,
      dueAtMs: due.dueAtMs,
      ...(parsed.note ? { note: parsed.note } : {}),
      ...(caller ? { caller } : {}),
    };
  } else if (parsed.action === "done" || parsed.action === "cancel") {
    operation = parsed.action === "done" ? "commitment.done" : "commitment.cancel";
    body = {
      schemaVersion: 1,
      commitmentId: parsed.commitmentId,
      ...(parsed.note ? { note: parsed.note } : {}),
      ...(caller ? { caller } : {}),
    };
  }

  const takesChanges = !["list", "show"].includes(parsed.action);
  let backend;
  try {
    backend = await resolveBackend(
      {
        backend: parsed.backend,
        backendSpecified: parsed.backend !== undefined,
      },
      ...(takesChanges ? [{ takesChanges: true }] : []),
    );
    if (backend.error) throw backend.error;
    const { result } = await requestBackend(
      backend.profile,
      { operation, body, requiredCapabilities: [COMMITMENTS_CAPABILITY] },
      backend.transportOptions,
    );
    if (parsed.json) {
      output(JSON.stringify(result));
      return 0;
    }
    const afterMs = now();
    if (parsed.action === "list") {
      const text = result.commitments?.length === 0 && (parsed.status || parsed.by || parsed.to)
        ? "No commitments matched."
        : formatCommitmentList(result, afterMs);
      output(text);
    } else if (parsed.action === "add") {
      const c = result.commitment;
      const prefix = result.created === false ? "Existing" : "Recorded";
      output(`${prefix} ${c.commitmentId} (due ${formatLocalTime(c.dueAtMs)}, to ${c.counterpart}): ${c.text}`);
    } else if (parsed.action === "show") {
      output(formatCommitmentShow(result.commitment, afterMs));
    } else if (parsed.action === "move") {
      const c = result.commitment;
      output(`Moved ${c.commitmentId} to ${formatLocalTime(c.dueAtMs)}: ${c.text}`);
    } else if (parsed.action === "done") {
      const c = result.commitment;
      output(`Done ${c.commitmentId}: ${c.text}`);
    } else if (parsed.action === "cancel") {
      const c = result.commitment;
      output(`Cancelled ${c.commitmentId}: ${c.text}`);
    }
    return 0;
  } catch (error) {
    const report = backendRequestErrorReport(error, backend?.profile);
    if (parsed.json) {
      output(JSON.stringify(report));
    } else {
      const verb = {
        add: "record the commitment",
        list: "list commitments",
        show: "read the commitment",
        move: "move the commitment",
        done: "complete the commitment",
        cancel: "cancel the commitment",
      }[parsed.action];
      errorOutput(errorText(report, verb, backend?.profile));
    }
    return 2;
  }
}
