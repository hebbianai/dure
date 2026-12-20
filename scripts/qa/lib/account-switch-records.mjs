// The weekly table of a backend's real account switches (#2675): the switches
// its transition records hold, by kind of agent and final state. The table is
// posted on a public issue, so it prints only counts, times, operation IDs and
// the closed codes a record holds: never an agent, an account, a path or
// message text. Pure: the store is read by account-switch-records.mjs.

const TOKEN = /^[A-Za-z0-9_.:-]{1,128}$/u;
const PROVIDERS = new Map([["claude", "Claude"], ["codex", "Codex"]]);
const INTERACTIONS = new Map([["native_cli", "terminal"], ["structured_protocol", "Chat"]]);
/** The kinds every table names, with or without a switch. */
const MAIN_KINDS = ["Claude, terminal", "Claude, Chat", "Codex, terminal", "Codex, Chat"];
const FINAL = ["committed", "repair_required", "source_retained", "superseded"];
const COLUMNS = ["Committed", "Repair required", "Source retained", "Superseded", "In progress"];

function token(value) {
  return typeof value === "string" && TOKEN.test(value) ? value : "unreadable";
}

/** Which login a profile names, for comparison only; never printed. */
function login(profile) {
  if (profile?.kind === "provider_default") return "provider default";
  if (profile?.kind === "credential_reference" && typeof profile.reference_id === "string") {
    return `account ${profile.reference_id}`;
  }
  return undefined;
}

function kindOf(provider, from, to) {
  const name = PROVIDERS.get(provider) ?? token(provider);
  const side = (interaction) => INTERACTIONS.get(interaction) ?? token(interaction);
  return from === to ? `${name}, ${side(from)}` : `${name}, ${side(from)} → ${side(to)}`;
}

function failureText(failure) {
  return failure ? `${token(failure.kind)} (${token(failure.providerCode)})` : undefined;
}

/** The reason a switch that didn't commit holds, as its record says it. */
function reasonOf(state, record) {
  if (state === "source_retained") return "the record holds no reason";
  if (state === "repair_required") return failureText(record.targetFailure) ?? "the record holds no failure";
  if (state === "superseded") {
    const failure = failureText(record.targetFailure) ?? "the record holds no failure";
    return `${failure}; superseded by ${token(record.supersededByOperationId)}`;
  }
  return `still ${token(state)}`;
}

/**
 * One row of `agent_runtime_transitions` as a transition, or
 * `{ unreadable: true }`. `moved` is whether it changes the agent's login:
 * its record names the logins on both sides. `agent` and `targetLogin` serve
 * comparisons only.
 */
export function readTransition(row) {
  let record;
  try {
    record = JSON.parse(row.record_json);
  } catch {
    return { unreadable: true };
  }
  const intent = record?.intent;
  const source = intent?.source;
  const from = login(source?.executionProfile);
  const to = login(intent?.targetExecutionProfile);
  if (!from || !to || typeof row.state !== "string") return { unreadable: true };
  const requestedAtMs = Number.isSafeInteger(intent.requestedAtMs) ? intent.requestedAtMs : row.created_at_ms;
  const final = FINAL.includes(row.state);
  return {
    operation: token(row.operation_id),
    agent: row.agent_id,
    state: row.state,
    kind: kindOf(source.providerId, source.interactionProfile, intent.targetInteractionProfile),
    toChat: intent.targetInteractionProfile === "structured_protocol",
    moved: from !== to,
    targetLogin: to,
    requestedAtMs,
    endedAtMs: final ? row.updated_at_ms : undefined,
    reason: row.state === "committed" ? undefined : reasonOf(row.state, record),
  };
}

/**
 * For each committed switch to a Chat, the time span in which a finished turn
 * was the agent's on its new login: from the commit to the agent's next
 * transition that names another login. `transitions` are one store's, oldest
 * first.
 */
export function turnWindows(transitions) {
  const windows = new Map();
  transitions.forEach((transition, index) => {
    if (!transition.moved || transition.state !== "committed" || !transition.toChat) return;
    const next = transitions.slice(index + 1).find((later) => (
      later.agent === transition.agent && later.targetLogin !== transition.targetLogin
    ));
    windows.set(transition.operation, {
      agent: transition.agent,
      afterMs: transition.endedAtMs,
      beforeMs: next ? next.requestedAtMs : Number.MAX_SAFE_INTEGER,
    });
  });
  return windows;
}

/** A duration the way a person reads it. */
export function duration(ms) {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 90) return `${seconds} s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 90) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} h ${minutes % 60} min`;
  return `${Math.floor(hours / 24)} d ${hours % 24} h`;
}

function utc(ms) {
  return new Date(ms).toISOString().slice(0, 16).replace("T", " ");
}

function row(kind, switches) {
  const count = (state) => switches.filter((s) => s.state === state).length;
  const times = switches.filter((s) => s.endedAtMs !== undefined)
    .map((s) => s.endedAtMs - s.requestedAtMs).sort((a, b) => a - b);
  const time = times.length === 0
    ? "–"
    : `${duration(times[Math.floor((times.length - 1) / 2)])} / ${duration(times.at(-1))}`;
  const inProgress = switches.length - FINAL.reduce((sum, state) => sum + count(state), 0);
  return `| ${kind} | ${switches.length} | ${FINAL.map(count).join(" | ")} | ${inProgress} | ${time} |`;
}

/**
 * The table for the switches among `transitions` (from `readTransition`,
 * oldest first) requested in the `days` before `untilMs`. `finished` maps a
 * committed Chat switch's operation to whether its agent finished a turn on
 * the new login; `undefined` when the store can't say.
 */
export function switchReport({ transitions, finished, days, untilMs, unreadable = 0 }) {
  const switches = transitions.filter((transition) => transition.moved);
  const byKind = new Map(MAIN_KINDS.map((kind) => [kind, []]));
  for (const transition of switches) {
    if (!byKind.has(transition.kind)) byKind.set(transition.kind, []);
    byKind.get(transition.kind).push(transition);
  }
  const kinds = [...MAIN_KINDS, ...[...byKind.keys()].filter((kind) => !MAIN_KINDS.includes(kind)).sort()];
  const lines = [
    `**Account switches, ${utc(untilMs - days * 86_400_000)} to ${utc(untilMs)} UTC** (${days} days, one backend's records)`,
    "",
    `| Agents | Switches | ${COLUMNS.join(" | ")} | Request to result, median / longest |`,
    `| --- | ${["---", ...COLUMNS].map(() => "---").join(" | ")} | --- |`,
    ...kinds.map((kind) => row(kind, byKind.get(kind))),
  ];

  const open = switches.filter((transition) => transition.state !== "committed");
  lines.push("", "**Not committed**");
  if (open.length === 0) lines.push("", "None.");
  else {
    lines.push("");
    for (const transition of open) {
      const after = transition.endedAtMs === undefined ? "" : `, result after ${duration(transition.endedAtMs - transition.requestedAtMs)}`;
      lines.push(`- \`${transition.operation}\` ${transition.kind}, requested ${utc(transition.requestedAtMs)}${after}: **${token(transition.state)}**, ${transition.reason}`);
    }
  }

  lines.push("", "**After a committed switch**", "");
  for (const kind of kinds) {
    const chats = byKind.get(kind).filter((s) => s.state === "committed" && s.toChat);
    if (chats.length === 0) continue;
    const known = chats.filter((s) => finished?.get(s.operation) !== undefined);
    if (known.length < chats.length) {
      lines.push(`- ${kind}: the store can't say for ${chats.length - known.length} of ${chats.length} switches whether the agent finished a turn on the new account.`);
    }
    if (known.length > 0) {
      const done = known.filter((s) => finished.get(s.operation)).length;
      lines.push(`- ${kind}: ${done} of ${known.length} finished a turn on the new account before the agent's next switch.`);
    }
  }
  lines.push("- Terminal agents: this store holds no turns of a terminal agent, so it can't say whether one finished a turn on the new account.");

  const none = MAIN_KINDS.filter((kind) => byKind.get(kind).length === 0);
  lines.push(
    "",
    "**Limits**",
    "",
    "- These are the switches one backend ran. Each record names the logins on both sides, so every switch counts, an agent's first included, and a move from the provider's own login to a Dure account counts too.",
    "- The time from request to result includes any wait for the agent's own work (`--when-idle`).",
    "- A `source_retained` record holds no reason: the refusal went only to whoever asked.",
  );
  if (none.length > 0) {
    lines.push(`- No switch of ${none.join("; ")} in these days: for them the stand-in run on each release is the only evidence.`);
  }
  if (unreadable > 0) lines.push(`- ${unreadable} transition records could not be read and are left out.`);
  return `${lines.join("\n")}\n`;
}
