// `dure status`: one-line status view across configured backends showing each
// agent's current state, parent/child grouping, what it waits for and from
// whom, and cross-host remote link health (#5711).
import { parseArgs } from "node:util";
import { ageText } from "./age-text.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { readAgentManagerLinks } from "./listed-agent-names.mjs";
import { CLIENT_LINK_CAPABILITY } from "./profile-messages-command.mjs";
import { calledNow } from "./run-agent-selection.mjs";
import { collectAllBackendsSessionQuery } from "./session-query-all-backends.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS, sessionQueryTimingError } from "./session-query.mjs";
import { namingProjection } from "./session-naming.mjs";
import { isSignedOut, sessionAgentState } from "./session-runtime-projection.mjs";
import { nameOrShortId, shortId, shortIds } from "./short-id.mjs";

export const STATUS_HELP = `dure status — one-line status across agents and what each one waits for

Usage:
  dure status [--backend ID] [--alive] [--hide-provider ID...] [--deadline-ms N] [--probe-budget-ms N] [--json]

Lists agents across all configured backends (or one backend with --backend ID),
showing each agent on one line with its current state, what it waits for, and
from whom (person, children, queued/held messages, remote links, or limits).
Children are indented under their managing parent when present.

Options:
  --backend ID          Inspect only one configured backend profile
  --alive               Include only live agents (exclude resting and exited)
  --hide-provider ID    Hide agents of this provider (repeatable)
  --deadline-ms N       Per-backend request deadline in ms (1-10000, default 2500)
  --probe-budget-ms N   Host probe budget in ms (1-10000, default 1000)
  --json                Emit one dure.status/v1 JSON object on stdout
  -h, --help            Show this help

Exit: 0 when at least one backend answered; 2 when no backend answered or arguments are invalid.
`;

const LIST_KIND = "dure.sessions.list";
const LIVENESS_RANK = Object.freeze({ alive: 3, resting: 2, exited: 1, unknown: 0 });
const MAX_NAMED_CHILDREN = 3;

const LINK_FAILURES = Object.freeze({
  unsupported: "backend predates client outbox",
  refused: "remote backend refused reads",
  unreachable: "remote backend unreachable",
  malformed: "malformed outbox response",
  stale: "backend profile mismatch",
  moved: "profile moved since consent",
  local: "local link error",
});

function invalid(message) {
  return Object.assign(new Error(message), { code: "dure_session_query_invalid" });
}

export function parseStatusArguments(args) {
  let values;
  let positionals;
  try {
    ({ values, positionals } = parseArgs({
      args,
      allowPositionals: true,
      options: {
        backend: { type: "string" },
        alive: { type: "boolean", default: false },
        "hide-provider": { type: "string", multiple: true },
        "deadline-ms": { type: "string" },
        "probe-budget-ms": { type: "string" },
        json: { type: "boolean", default: false },
        help: { type: "boolean", short: "h", default: false },
      },
    }));
  } catch (error) {
    throw invalid(error.message);
  }
  if (values.help) return { help: true };
  if (positionals.length > 0) {
    throw invalid(`dure status takes no positional arguments (got ${JSON.stringify(positionals[0])}). See dure status --help.`);
  }
  const deadlineMs = values["deadline-ms"] === undefined ? undefined : Number(values["deadline-ms"]);
  const probeBudgetMs = values["probe-budget-ms"] === undefined ? undefined : Number(values["probe-budget-ms"]);
  const timing = sessionQueryTimingError("list", deadlineMs, probeBudgetMs);
  if (timing) throw invalid(timing.error.message);
  return {
    help: false,
    backend: values.backend,
    backendSpecified: values.backend !== undefined,
    alive: values.alive === true,
    hideProvider: values["hide-provider"] ?? [],
    deadlineMs,
    probeBudgetMs,
    json: values.json === true,
  };
}

function formatClock(ms, nowMs) {
  if (!Number.isSafeInteger(ms)) return "";
  const at = new Date(ms);
  const now = new Date(nowMs);
  const sameDay = at.getFullYear() === now.getFullYear() &&
    at.getMonth() === now.getMonth() && at.getDate() === now.getDate();
  const options = sameDay
    ? { hour: "numeric", minute: "2-digit" }
    : { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" };
  return new Intl.DateTimeFormat("en-US", options).format(at).replaceAll("\u202f", " ");
}

function plural(n, word, many = `${word}s`) {
  return `${n} ${n === 1 ? word : many}`;
}

function choiceParent(choice, backendProfileId) {
  if (!choice) return undefined;
  if (choice.topLevel === true) return null;
  if (typeof choice.agentId === "string") return { agentId: choice.agentId, backendProfileId };
  return undefined;
}

function runParentOf(entry, backendProfileId) {
  const runParent = entry?.runParent;
  if (typeof runParent?.agentId === "string") return { agentId: runParent.agentId, backendProfileId };
  if (typeof runParent?.leadAgentId === "string") return { agentId: runParent.leadAgentId, backendProfileId };
  return null;
}

/** Resolves an agent's managing parent across local and remote backends:
 * explicit `managerChoice` (server link then own link) > `noticeParents`
 * (server then own) > `runParent` (server then own). */
function resolveAgentParent(agentId, backendProfileId, localId, own, server) {
  const serverEntry = server?.links?.get(agentId);
  const ownEntry = own?.links?.get(agentId);
  const serverChoice = choiceParent(serverEntry?.managerChoice, localId);
  if (serverChoice !== undefined) return serverChoice;
  const ownChoice = choiceParent(ownEntry?.managerChoice, backendProfileId);
  if (ownChoice !== undefined) return ownChoice;
  const serverNotice = server?.noticeParents?.get(agentId);
  if (typeof serverNotice === "string") return { agentId: serverNotice, backendProfileId: localId };
  const ownNotice = own?.noticeParents?.get(agentId);
  if (typeof ownNotice === "string") return { agentId: ownNotice, backendProfileId };
  return runParentOf(serverEntry, localId) ?? runParentOf(ownEntry, backendProfileId);
}

/** Reads `client_link.consents` from the local backend when supported. */
async function readClientLinks(localBackend, { requestBackend, deadlineMs, signal }) {
  if (!localBackend?.profile || localBackend.error ||
      !localBackend.profile.expected?.capabilities?.includes(CLIENT_LINK_CAPABILITY)) {
    return [];
  }
  try {
    const response = await requestBackend(localBackend.profile, {
      operation: "client_link.consents",
      body: { schemaVersion: 1 },
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
    }, { ...localBackend.transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal ? { signal } : {}) });
    const consents = Array.isArray(response?.result?.consents) ? response.result.consents : [];
    return consents
      .filter((entry) => entry?.holds === true && entry.link && entry.consent?.profileId)
      .map((entry) => ({
        profileId: entry.consent.profileId,
        phase: entry.link.phase ?? "unknown",
        lastFailure: entry.link.lastFailure ?? null,
        loginDenied: entry.link.loginDenied === true,
        held: Number.isSafeInteger(entry.link.held) ? entry.link.held : 0,
        delivered: Number.isSafeInteger(entry.link.delivered) ? entry.link.delivered : 0,
        notDelivered: Number.isSafeInteger(entry.link.notDelivered) ? entry.link.notDelivered : 0,
        lastReadAtMs: Number.isSafeInteger(entry.link.lastReadAtMs) ? entry.link.lastReadAtMs : null,
        waiting: Array.isArray(entry.link.waiting) ? entry.link.waiting : [],
      }));
  } catch {
    return [];
  }
}

function remoteWaitingForAgent(links, backendProfileId, localBackendId, agent) {
  const matches = [];
  for (const link of links) {
    for (const item of link.waiting) {
      const targetBackend = item.on ?? localBackendId;
      if (targetBackend !== backendProfileId) continue;
      const byId = item.agentId && agent.agentId && item.agentId === agent.agentId;
      const byName = !item.agentId && item.name && agent.name && item.name === agent.name;
      if (byId || byName) {
        matches.push({
          fromProfileId: link.profileId,
          count: Number.isSafeInteger(item.count) ? item.count : 1,
          oldestSentAtMs: Number.isSafeInteger(item.oldestSentAtMs) ? item.oldestSentAtMs : null,
        });
      }
    }
  }
  return matches;
}

function remoteWaitingNote(remoteWaiting, nowMs) {
  if (!remoteWaiting.length) return null;
  const count = remoteWaiting.reduce((sum, item) => sum + item.count, 0);
  const from = [...new Set(remoteWaiting.map((item) => item.fromProfileId))];
  const oldest = remoteWaiting.map((item) => item.oldestSentAtMs).filter(Number.isSafeInteger);
  const sinceMs = oldest.length ? Math.min(...oldest) : null;
  const age = sinceMs !== null ? ` (oldest ${ageText(sinceMs, nowMs)})` : "";
  return {
    kind: "remote_messages",
    summary: `${plural(count, "remote message")} from ${from.join(", ")}${age}`,
    from,
    count,
    ...(sinceMs !== null ? { sinceMs } : {}),
  };
}

function extractSessionAgents(session, backendProfileId) {
  const named = namingProjection(session);
  const runtime = session.chatRuntime ? "chat" : "terminal";
  const liveness = session.resting ? "resting" : (session.liveness?.state ?? "unknown");
  if (named.agents.length > 0) {
    return named.agents.map((agent) => ({
      backendProfileId,
      agentId: agent.id ?? null,
      sessionId: session.sessionId,
      workspaceId: session.workspaceId,
      name: calledNow({ givenName: agent.givenName, name: agent.displayName ?? agent.name ?? agent.id }) ?? agent.id ?? session.sessionId,
      project: agent.project ?? null,
      provider: session.provider?.id ?? "unknown",
      runtime,
      liveness,
      session,
    }));
  }
  return [{
    backendProfileId,
    agentId: null,
    sessionId: session.sessionId,
    workspaceId: session.workspaceId,
    name: session.sessionId,
    project: null,
    provider: session.provider?.id ?? "unknown",
    runtime,
    liveness,
    session,
  }];
}

function summarizeAgent(entry, remoteWaiting, nowMs) {
  const { session, liveness } = entry;
  const observedAtMs = Number.isSafeInteger(session.liveness?.observedAtMs) ? session.liveness.observedAtMs : nowMs;
  const remoteNote = remoteWaitingNote(remoteWaiting, observedAtMs);

  if (liveness === "resting") {
    const age = Number.isSafeInteger(session.resting?.sinceMs)
      ? formatDuration(Math.max(0, observedAtMs - session.resting.sinceMs))
      : null;
    const base = age ? `resting (${age})` : "resting";
    return {
      status: "resting",
      oneLine: remoteNote ? `${base} · ${remoteNote.summary}` : base,
      waitsFor: remoteNote,
    };
  }
  if (liveness === "exited") {
    const code = session.failure?.code;
    return { status: "exited", oneLine: code ? `exited (${code})` : "exited", waitsFor: null };
  }

  const state = sessionAgentState(session);
  if (!state) {
    return { status: "unknown", oneLine: "status unavailable", waitsFor: null };
  }

  if (isSignedOut(state) || session.chatRuntime?.reasonCode) {
    return {
      status: "needs_attention",
      oneLine: "waiting for sign-in from person",
      waitsFor: { kind: "person", summary: "sign-in", from: ["person"] },
    };
  }
  if (session.folderQuestion) {
    return {
      status: "needs_attention",
      oneLine: "waiting for folder trust from person",
      waitsFor: { kind: "person", summary: "folder trust", from: ["person"] },
    };
  }
  if (state.startupGate === "code_mode") {
    return {
      status: "needs_attention",
      oneLine: "waiting for Code Mode choice from person",
      waitsFor: { kind: "person", summary: "Code Mode choice", from: ["person"] },
    };
  }
  if (state.attention === "approval_required") {
    return {
      status: "needs_attention",
      oneLine: "waiting for approval from person",
      waitsFor: { kind: "person", summary: "approval", from: ["person"] },
    };
  }
  if (state.attention === "input_required") {
    if ((state.inputReason === "held_prompts" || state.inputReason === "terminal_dialog") && session.heldPrompts) {
      const { count, sinceMs, openedByEnter } = session.heldPrompts;
      const blocker = openedByEnter ? "open dialog" : "unsent draft";
      const age = formatDuration(Math.max(0, observedAtMs - sinceMs));
      return {
        status: "needs_attention",
        oneLine: `waiting for person (${blocker} holding ${plural(count, "message")} for ${age})`,
        waitsFor: { kind: "person", summary: `${blocker} holding ${plural(count, "message")}`, from: ["person"], count, sinceMs },
      };
    }
    if (state.inputReason === "resume_choice") {
      return {
        status: "needs_attention",
        oneLine: "waiting for resume choice from person",
        waitsFor: { kind: "person", summary: "resume choice", from: ["person"] },
      };
    }
    if (state.inputReason === "start_held") {
      return {
        status: "needs_attention",
        oneLine: "waiting for person (startup held)",
        waitsFor: { kind: "person", summary: "startup held", from: ["person"] },
      };
    }
    return {
      status: "needs_attention",
      oneLine: "waiting for input from person",
      waitsFor: { kind: "person", summary: "input", from: ["person"] },
    };
  }
  if (state.attention === "error") {
    const recovery = session.recoveryWaits?.find((wait) => !entry.agentId || wait.agentId === entry.agentId) ??
      session.recoveryWaits?.[0];
    if (recovery) {
      const at = formatClock(recovery.resumeAtMs, observedAtMs);
      const isLimit = Boolean(session.limitStop) || state.turnFailure === "usage_limit" || state.turnFailure === "rate_limit";
      return {
        status: "waiting",
        oneLine: isLimit
          ? (at ? `waiting on limit reset (auto-continues at ${at})` : "waiting on limit reset")
          : (at ? `waiting on automatic retry (auto-continues at ${at})` : "waiting on automatic retry"),
        waitsFor: {
          kind: isLimit ? "limit" : "recovery",
          summary: isLimit ? "limit reset" : "automatic retry",
          from: ["provider"],
          ...(Number.isSafeInteger(recovery.resumeAtMs) ? { untilMs: recovery.resumeAtMs } : {}),
        },
      };
    }
    if (session.limitStop || state.turnFailure === "usage_limit" || state.turnFailure === "rate_limit") {
      const resetsAtMs = session.limitStop?.resetsAtMs ?? session.chatRuntime?.limitResetsAtMs;
      const at = formatClock(resetsAtMs, observedAtMs);
      return {
        status: "error",
        oneLine: at ? `stopped at usage limit (resets ${at})` : "stopped at usage limit",
        waitsFor: {
          kind: "limit", summary: "usage limit reset", from: ["provider"],
          ...(Number.isSafeInteger(resetsAtMs) ? { untilMs: resetsAtMs } : {}),
        },
      };
    }
    const reason = state.turnFailure ? ` (${state.turnFailure})` : "";
    return {
      status: "error",
      oneLine: `stopped on error${reason}`,
      waitsFor: { kind: "error", summary: state.turnFailure ?? "turn error", from: ["person"] },
    };
  }

  const held = session.heldPrompts;
  const queued = session.chatRuntime?.queuedInputs;
  const queueNote = held
    ? {
      kind: "person",
      summary: `${held.openedByEnter ? "open dialog" : "unsent draft"} holding ${plural(held.count, "message")} (${formatDuration(Math.max(0, observedAtMs - held.sinceMs))})`,
      from: ["person"], count: held.count, sinceMs: held.sinceMs,
    }
    : queued
      ? {
        kind: "messages",
        summary: `${plural(queued.count, "message")} queued (${formatDuration(Math.max(0, observedAtMs - queued.sinceMs))}${queued.turnCompletedWhileWaiting ? ", still queued after turn" : ""})`,
        from: ["inbox"], count: queued.count, sinceMs: queued.sinceMs,
      }
      : remoteNote;

  if (state.compactingSinceMs !== undefined) {
    const age = formatDuration(Math.max(0, observedAtMs - state.compactingSinceMs));
    return {
      status: "working",
      oneLine: `compacting (${age})`,
      waitsFor: { kind: "compaction", summary: "context compaction", from: ["provider"], sinceMs: state.compactingSinceMs },
    };
  }
  if (state.backgroundWork) {
    return {
      status: "working",
      oneLine: queueNote ? `waiting + background work · ${queueNote.summary}` : "waiting + background work",
      waitsFor: queueNote,
    };
  }
  if (state.activity === "working") {
    if (state.progress?.progress_unconfirmed) {
      return {
        status: "working",
        oneLine: "working · progress unconfirmed",
        waitsFor: { kind: "unconfirmed", summary: "no recent provider progress", from: ["provider"] },
      };
    }
    const phase = state.progress?.report?.phase;
    const base = phase ? `working (${phase})` : "working";
    return {
      status: "working",
      oneLine: queueNote ? `${base} · ${queueNote.summary}` : base,
      waitsFor: queueNote,
    };
  }

  if (queueNote) {
    return { status: "waiting", oneLine: `waiting: ${queueNote.summary}`, waitsFor: queueNote };
  }
  const idleMs = session.runtime?.semanticIdleMs ? Number(session.runtime.semanticIdleMs) : null;
  return {
    status: "idle",
    oneLine: idleMs ? `idle (${formatDuration(idleMs)})` : "idle",
    waitsFor: null,
  };
}

function childShortStatus(child) {
  if (child.status === "needs_attention" && child.waitsFor?.summary) return `needs ${child.waitsFor.summary}`;
  if (child.status === "error") return child.oneLine;
  return child.status;
}

function applyChildWaits(agents) {
  const byKey = new Map();
  const childrenOf = new Map();
  for (const agent of agents) {
    if (agent.agentId) byKey.set(`${agent.backendProfileId}\0${agent.agentId}`, agent);
  }
  for (const agent of agents) {
    if (!agent.parentAgentId || !agent.parentBackendProfileId) continue;
    const parentKey = `${agent.parentBackendProfileId}\0${agent.parentAgentId}`;
    if (!byKey.has(parentKey)) continue;
    const list = childrenOf.get(parentKey) ?? [];
    list.push(agent);
    childrenOf.set(parentKey, list);
  }
  // Iterate to a fixed point so multi-level parent/child trees propagate
  // upward regardless of session listing order.
  const baseKind = new Map();
  for (const [parentKey] of childrenOf) {
    const parent = byKey.get(parentKey);
    if (parent.status === "idle") baseKind.set(parentKey, "idle");
    else if (parent.status === "working" && parent.waitsFor === null && parent.oneLine === "waiting + background work") {
      baseKind.set(parentKey, "background");
    }
  }
  for (let changed = true; changed;) {
    changed = false;
    for (const [parentKey, children] of childrenOf) {
      const mode = baseKind.get(parentKey);
      if (!mode) continue;
      const parent = byKey.get(parentKey);
      const active = children.filter((child) => ["working", "needs_attention", "waiting", "error"].includes(child.status));
      if (active.length === 0) continue;
      const shown = active.slice(0, MAX_NAMED_CHILDREN).map((child) => `${child.name} (${childShortStatus(child)})`);
      const more = active.length > MAX_NAMED_CHILDREN ? `, +${active.length - MAX_NAMED_CHILDREN} more` : "";
      const summary = `${plural(active.length, "child", "children")}: ${shown.join(", ")}${more}`;
      const nextStatus = mode === "idle" ? "waiting" : parent.status;
      const nextLine = mode === "idle" ? `waiting on ${summary}` : `waiting + background work · ${summary}`;
      if (parent.status !== nextStatus || parent.oneLine !== nextLine) {
        parent.status = nextStatus;
        parent.oneLine = nextLine;
        parent.waitsFor = {
          kind: "children",
          summary: plural(active.length, "child", "children"),
          from: active.map((child) => child.name),
          count: active.length,
        };
        changed = true;
      }
    }
  }
}

/** Collects a unified one-line status report across all configured backends
 * (or one backend when `options.backendSpecified` is true). */
export async function collectStatusReport(options, {
  collect,
  resolveBackend,
  localBackend = null,
  registry = null,
  hmuxCommand,
  loadCatalog,
  requestBackend = performBackendProfileRequest,
  signal,
  now = Date.now,
}) {
  const startedAt = now();
  const baseQuery = {
    action: "list",
    hmuxCommand,
    registry,
    deadlineMs: options.deadlineMs,
    probeBudgetMs: options.probeBudgetMs,
    signal,
    requestBackend,
  };
  let sessionReport;
  const resolvedBackends = new Map();
  const resolveAndCache = async (id) => {
    if (!resolvedBackends.has(id)) resolvedBackends.set(id, await resolveBackend(id));
    return resolvedBackends.get(id);
  };

  if (options.backendSpecified) {
    const selected = await resolveAndCache(options.backend);
    const single = await collect({ ...baseQuery, backend: selected });
    const ok = single.kind === LIST_KIND;
    sessionReport = {
      complete: ok && Boolean(single.complete),
      partial: !ok || Boolean(single.partial),
      backends: [{
        backendProfileId: options.backend,
        status: ok ? "ok" : "error",
        ...(ok ? { source: single.source } : { error: single.error }),
      }],
      sessions: ok ? single.sessions.map((session) => ({ backendProfileId: options.backend, ...session })) : [],
    };
  } else {
    sessionReport = await collectAllBackendsSessionQuery({
      query: baseQuery,
      collect,
      resolveBackend: resolveAndCache,
      ...(loadCatalog ? { loadCatalog } : {}),
    });
    if (sessionReport?.kind === "dure.sessions.error" || !Array.isArray(sessionReport?.sessions)) {
      return {
        schemaVersion: 1,
        apiVersion: "dure.status/v1",
        kind: "dure.status.error",
        error: sessionReport?.error ?? { code: "dure_session_query_failed", message: "Backend catalog could not be read." },
        durationMs: Math.max(0, now() - startedAt),
        exitCode: 2,
      };
    }
  }

  const hidden = new Set(options.hideProvider ?? []);
  const sessions = sessionReport.sessions.filter((session) => {
    if (hidden.has(session.provider?.id)) return false;
    if (options.alive && session.liveness?.state !== "alive") return false;
    return true;
  });

  const localId = localBackend?.profile?.id ?? "local";
  if (localBackend?.profile && !resolvedBackends.has(localId)) {
    resolvedBackends.set(localId, localBackend);
  }

  // Extract raw entries and deduplicate per (backendProfileId, agentId),
  // preferring live rows over resting over exited rows.
  const raw = [];
  const dedup = new Map();
  for (const session of sessions) {
    const backendProfileId = session.backendProfileId ?? localId;
    for (const entry of extractSessionAgents(session, backendProfileId)) {
      if (!entry.agentId) {
        raw.push(entry);
        continue;
      }
      const key = `${backendProfileId}\0${entry.agentId}`;
      const prev = dedup.get(key);
      if (!prev || LIVENESS_RANK[entry.liveness] > LIVENESS_RANK[prev.liveness]) {
        dedup.set(key, entry);
      }
    }
  }
  const entries = [...dedup.values(), ...raw];

  // Collect manager/parent links per backend + cross-host server links + client links in parallel.
  const idsByBackend = new Map();
  for (const entry of entries) {
    if (!isDureDomainIdV1(entry.agentId)) continue;
    const list = idsByBackend.get(entry.backendProfileId) ?? [];
    list.push(entry.agentId);
    idsByBackend.set(entry.backendProfileId, list);
  }
  const linkDeadlineMs = options.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS;
  const linkOpts = { requestBackend, deadlineMs: linkDeadlineMs, signal };

  const backendIds = [...idsByBackend.keys()];
  const [ownLinksList, serverLinksList, allLinks] = await Promise.all([
    Promise.all(backendIds.map(async (id) => {
      const backend = resolvedBackends.get(id) ?? (id === localId ? localBackend : null);
      return [id, await readAgentManagerLinks(backend, idsByBackend.get(id), linkOpts)];
    })),
    Promise.all(backendIds.filter((id) => id !== localId).map(async (id) => [
      id,
      await readAgentManagerLinks(localBackend, idsByBackend.get(id), { ...linkOpts, profileId: id }),
    ])),
    readClientLinks(localBackend, linkOpts),
  ]);
  const links = options.backendSpecified && options.backend !== localId
    ? allLinks.filter((link) => link.profileId === options.backend || link.waiting.some((item) => item.on === options.backend))
    : allLinks;
  const ownLinks = new Map(ownLinksList);
  const serverLinks = new Map(serverLinksList);

  const nowMs = now();
  const agents = entries.map((entry) => {
    const own = ownLinks.get(entry.backendProfileId);
    const server = serverLinks.get(entry.backendProfileId);
    const parent = entry.agentId
      ? resolveAgentParent(entry.agentId, entry.backendProfileId, localId, own, server)
      : null;
    const remoteWaiting = remoteWaitingForAgent(links, entry.backendProfileId, localId, entry);
    const summary = summarizeAgent(entry, remoteWaiting, nowMs);
    return {
      backendProfileId: entry.backendProfileId,
      agentId: entry.agentId,
      sessionId: entry.sessionId,
      workspaceId: entry.workspaceId,
      name: entry.name,
      project: entry.project,
      provider: entry.provider,
      runtime: entry.runtime,
      liveness: entry.liveness,
      parentAgentId: parent?.agentId ?? null,
      parentBackendProfileId: parent?.backendProfileId ?? null,
      status: summary.status,
      oneLine: summary.oneLine,
      waitsFor: summary.waitsFor,
    };
  });

  applyChildWaits(agents);

  const anyOk = sessionReport.backends.some((backend) => backend.status === "ok");
  return {
    schemaVersion: 1,
    apiVersion: "dure.status/v1",
    kind: "dure.status",
    complete: sessionReport.complete,
    partial: sessionReport.partial,
    observedAtMs: nowMs,
    durationMs: Math.max(0, now() - startedAt),
    backends: sessionReport.backends,
    agents,
    links,
    exitCode: anyOk ? 0 : 2,
  };
}

function linkSummaryLine(link, nowMs) {
  if (link.phase === "parked") {
    if (link.loginDenied) return `${link.profileId}: parked — SSH login denied (retries within an hour)`;
    return `${link.profileId}: parked — ${LINK_FAILURES[link.lastFailure] ?? "failed"}`;
  }
  if (link.phase === "retrying") {
    return `${link.profileId}: retrying — ${LINK_FAILURES[link.lastFailure] ?? "failed"}`;
  }
  if (link.waiting.length > 0) {
    const items = link.waiting.map((item) => {
      const target = item.agentId ? nameOrShortId(item.name ?? item.agentId, item.agentId) : shortId(item.name ?? "?");
      const age = Number.isSafeInteger(item.oldestSentAtMs) ? ` (oldest ${ageText(item.oldestSentAtMs, nowMs)} ago)` : "";
      return `${plural(item.count, "message")} waiting for ${target}${item.on ? ` on ${item.on}` : ""}${age}`;
    });
    return `${link.profileId}: ${items.join("; ")}`;
  }
  return null;
}

export function formatStatusReport(report, { nowMs = report.observedAtMs ?? Date.now() } = {}) {
  const show = shortIds(report.agents.map((agent) => agent.agentId ?? agent.sessionId));
  const agentMap = new Map();
  for (const agent of report.agents) {
    if (agent.agentId) agentMap.set(`${agent.backendProfileId}\0${agent.agentId}`, agent);
  }

  const lines = [];
  const multipleBackends = report.backends.length > 1;
  const backendsWithAgents = new Set(report.agents.map((agent) => agent.backendProfileId));
  const listedBackends = report.backends.filter((backend) =>
    backend.status === "ok" && (backend.sameBackendAs === undefined || backendsWithAgents.has(backend.backendProfileId)));

  for (const backend of listedBackends) {
    const own = report.agents.filter((agent) => agent.backendProfileId === backend.backendProfileId);
    if (own.length === 0 && !multipleBackends) continue;
    if (multipleBackends) lines.push(`[${backend.backendProfileId}]`);
    const indentBase = multipleBackends ? "  " : "";

    const byParent = new Map();
    const roots = [];
    for (const agent of own) {
      const sameBackendParent = agent.parentAgentId &&
        agent.parentBackendProfileId === backend.backendProfileId &&
        agentMap.has(`${backend.backendProfileId}\0${agent.parentAgentId}`);
      if (sameBackendParent) {
        const list = byParent.get(agent.parentAgentId) ?? [];
        list.push(agent);
        byParent.set(agent.parentAgentId, list);
      } else {
        roots.push(agent);
      }
    }

    const visited = new Set();
    const emit = (agent, depth) => {
      const visitKey = `${agent.backendProfileId}\0${agent.agentId ?? agent.sessionId}`;
      if (visited.has(visitKey)) return;
      visited.add(visitKey);
      const prefix = indentBase + "  ".repeat(depth);
      const label = agent.project && !agent.name.includes("/") ? `${agent.project}/${agent.name}` : agent.name;
      const id = show(agent.agentId ?? agent.sessionId);
      const crossHostParent = agent.parentAgentId && agent.parentBackendProfileId &&
        agent.parentBackendProfileId !== agent.backendProfileId
        ? agentMap.get(`${agent.parentBackendProfileId}\0${agent.parentAgentId}`)
        : null;
      const parentSuffix = crossHostParent
        ? ` · under ${crossHostParent.backendProfileId}/${crossHostParent.name}`
        : agent.parentAgentId && agent.parentBackendProfileId &&
            agent.parentBackendProfileId !== agent.backendProfileId
          ? ` · under ${agent.parentBackendProfileId}/${shortId(agent.parentAgentId)}`
          : "";
      lines.push(`${prefix}${label} [${id}]  ${agent.oneLine}${parentSuffix}`);
      if (agent.agentId && byParent.has(agent.agentId)) {
        for (const child of byParent.get(agent.agentId)) emit(child, depth + 1);
      }
    };
    if (own.length === 0) {
      lines.push(`${indentBase}(no agents)`);
    } else {
      for (const root of roots) emit(root, 0);
      for (const agent of own) emit(agent, 0);
    }
  }

  const unavailable = report.backends.filter((backend) => backend.status === "error");
  if (lines.length === 0 && unavailable.length === 0) {
    lines.push("No Dure agents.");
  }

  const linkLines = (report.links ?? []).map((link) => linkSummaryLine(link, nowMs)).filter(Boolean);
  if (linkLines.length > 0) {
    if (lines.length > 0) lines.push("");
    lines.push("Remote links:");
    for (const line of linkLines) lines.push(`  ${line}`);
  }

  for (const backend of report.backends) {
    if (backend.status === "error") {
      const code = backend.error?.code ?? "unavailable";
      const message = backend.error?.message ? `: ${backend.error.message}` : "";
      lines.push(`Backend ${backend.backendProfileId} unavailable: ${code}${message}`);
    } else if (backend.sameBackendAs !== undefined) {
      lines.push(`Backend ${backend.backendProfileId} is the same backend as ${backend.sameBackendAs}: listed once.`);
    }
  }

  return `${lines.join("\n")}\n`;
}

export async function runStatusCommand(args, {
  collect,
  createCollector,
  resolveBackend,
  localBackend = null,
  resolveLocalBackend,
  registry = null,
  loadRegistry,
  hmuxCommand,
  loadCatalog,
  requestBackend = performBackendProfileRequest,
  signal,
  output = (text) => process.stdout.write(text),
  stderr = (text) => process.stderr.write(text),
} = {}) {
  let options;
  try {
    options = parseStatusArguments(args);
  } catch (error) {
    if (args.includes("--json")) {
      output(`${JSON.stringify({
        schemaVersion: 1, apiVersion: "dure.status/v1", kind: "dure.status.error",
        error: { code: error.code ?? "dure_session_query_invalid", message: error.message },
      })}\n`);
    } else {
      stderr(`${error.message}\n`);
    }
    return 2;
  }
  if (options.help) {
    output(STATUS_HELP);
    return 0;
  }
  const resolvedLocal = localBackend ?? (resolveLocalBackend ? await resolveLocalBackend() : null);
  const resolvedRegistry = registry ?? (loadRegistry ? loadRegistry() : null);
  const resolvedCollect = collect ?? createCollector({ alive: options.alive, localBackend: resolvedLocal });
  const report = await collectStatusReport(options, {
    collect: resolvedCollect, resolveBackend, localBackend: resolvedLocal, registry: resolvedRegistry,
    hmuxCommand: typeof hmuxCommand === "function" ? hmuxCommand() : hmuxCommand, loadCatalog, requestBackend, signal,
  });
  if (report.kind === "dure.status.error") {
    if (options.json) {
      output(`${JSON.stringify(report)}\n`);
    } else {
      stderr(`${report.error?.message ?? report.error?.code ?? "Status query failed."}\n`);
    }
    return report.exitCode;
  }
  output(options.json ? `${JSON.stringify(report)}\n` : formatStatusReport(report));
  return report.exitCode;
}
