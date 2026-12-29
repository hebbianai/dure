// dure whoami: the Agent this process runs for (callerAgent), as the app's
// Agent list or else its Run record names it; outside a Chat agent's tool
// shell and a managed Session, an explicit or legacy name or the nearest
// worktree. A missing or ambiguous owner fails, and no other identity is
// substituted for it.
import { isAbsolute, relative, resolve as resolvePath, sep } from "node:path";
import { recordedAgentBackend, requestWithin } from "./backend-query-context.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { agentDisplayName, agentsInSession, matchingAgents } from "./client-registry.mjs";
import { isDirectIdentity, listedNow, readAgentNames } from "./listed-agent-names.mjs";
import { CommandExit } from "./process-exit.mjs";

const WHOAMI_NAME_DEADLINE_MS = 2500;

export const WHOAMI_HELP = `dure whoami — print the current agent's latest IDE identity

Usage:
  dure whoami              Print only the latest display name
  dure whoami --json       Print display name and stable identity fields
  dure whoami --agent NAME Resolve an agent explicitly when run outside its pane
  dure whoami --json --strict-session ID
                           Require one unique local registry session and stable ID

The command identifies the current agent by the Agent a Chat agent's tool shell
names (DURE_AGENT_ID), else by HMUX_SESSION_ID (or the legacy HEBBIAN_SESSION),
then reads the latest Dure registry. An agent it does not have is named by the
Run that started it, when this computer's backend has one; --json then gives
what that record and the session say, and null for the rest. A missing or
ambiguous owner fails; it never substitutes another agent, from --agent or the
working directory.
Outside a session and a Chat tool shell, --agent, a unique legacy name or the
unique nearest worktree can identify an agent. JSON includes source:
caller_agent, session, strict_session, explicit_agent, legacy_agent or
worktree. Renaming changes only the display name.
It does not move the worktree, rename the branch, restart the provider, or
change the session ID.
HMUX_SESSION_NAME remains the launch-time value because a running process
environment cannot be rewritten.`;

function failWhoami(fail, code, message, json) {
  if (json) {
    process.stderr.write(
      `${JSON.stringify({ schemaVersion: 1, code, message })}\n`,
    );
    throw new CommandExit(1);
  }
  fail(`${code}: ${message}`);
}

/** The Agent this process runs for (callerAgent) is authoritative: hints
 * cannot replace one that is not known. */
async function resolveSelf(opts, { loadRegistry, fail, environment, cwd, callerBackend, backendOf, requestBackend }) {
  const unique = (matches, source, unread) => {
    if (matches.length !== 1) {
      failWhoami(fail, `dure_whoami_${source}_${matches.length === 0 ? "unregistered" : "ambiguous"}`,
        `Could not identify one agent from ${source}.${unread ? ` This computer's backend could not say either (${unread}).` : ""} ` +
          "Check dure diagnostics --json and dure ls; no other identity was substituted.", opts.json);
    }
    return { agent: matches[0], source };
  };
  // A list that is there but cannot be read may name the caller, so it fails.
  const caller = await callerAgent({
    loadRegistry: () => loadRegistry({ mayBeAbsent: true }),
    environment,
    ...(callerBackend ? { callerBackend } : {}),
    ...(requestBackend ? { requestBackend } : {}),
  });
  const managed = environment.HMUX_SESSION_ID;
  const legacy = environment.HEBBIAN_SESSION;
  if (caller.source !== "caller_agent" && managed && legacy && managed !== legacy) {
    failWhoami(fail, "dure_whoami_session_conflict", "Managed and legacy session identities disagree. Inspect the current session; no agent was selected.", opts.json);
  }
  if (caller.source) return unique(caller.agents, caller.source, caller.unread);
  const reg = loadRegistry();
  const lookup = requestBackend ?? requestWithin({ deadlineMs: WHOAMI_NAME_DEADLINE_MS });
  if (legacy) return unique(agentsInSession(reg, legacy), "session");
  if (opts.agent) {
    const now = await listedNow({ registry: reg, selector: opts.agent, backendOf, requestBackend: lookup });
    return unique(matchingAgents(now, opts.agent), "explicit_agent");
  }
  if (environment.HEBBIAN_AGENT) {
    const now = await listedNow({ registry: reg, selector: environment.HEBBIAN_AGENT, backendOf, requestBackend: lookup });
    return unique(now.agents.filter(
      (x) =>
        x.name === environment.HEBBIAN_AGENT ||
        agentDisplayName(x) === environment.HEBBIAN_AGENT,
    ), "legacy_agent");
  }
  const candidates = reg.agents.filter((agent) => {
    if (typeof agent.worktree !== "string" || !isAbsolute(agent.worktree)) return false;
    const child = relative(agent.worktree, cwd);
    return child === "" || (!isAbsolute(child) && child !== ".." && !child.startsWith(`..${sep}`));
  });
  const depth = Math.max(...candidates.map((agent) => resolvePath(agent.worktree).length));
  return unique(candidates.filter((agent) => resolvePath(agent.worktree).length === depth), "worktree");
}

function resolveStrictSessionIdentity(reg, sessionId, json, fail) {
  if (
    typeof sessionId !== "string" ||
    sessionId !== sessionId.trim() ||
    !sessionId ||
    Buffer.byteLength(sessionId, "utf8") > 512 ||
    /[\u0000-\u001f\u007f]/.test(sessionId) ||
    !Array.isArray(reg?.agents)
  ) {
    failWhoami(
      fail,
      "dure_whoami_strict_session_invalid",
      "strict whoami requires one canonical session ID and a valid registry",
      json,
    );
  }
  const matches = reg.agents.filter((agent) => agent?.sessionId === sessionId);
  // No match means this session is not an agent at all — a plain shell pane,
  // or a terminal the user opened. That is a different answer from "more than
  // one agent claims this session", and only the latter is unsafe to resolve.
  if (matches.length === 0) {
    failWhoami(
      fail,
      "dure_whoami_strict_session_unregistered",
      `no registry agent owns this session: ${sessionId}`,
      json,
    );
  }
  if (matches.length !== 1) {
    failWhoami(
      fail,
      "dure_whoami_strict_session_ambiguous",
      `strict whoami requires exactly one registry session: ${sessionId}`,
      json,
    );
  }
  const agent = matches[0];
  if (agent.kind !== "pty") {
    failWhoami(
      fail,
      "dure_whoami_strict_transport_unsupported",
      "strict whoami only accepts a local pty agent identity",
      json,
    );
  }
  if (
    typeof agent.id !== "string" ||
    !/^agent-[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(agent.id) ||
    reg.agents.filter((candidate) => candidate?.id === agent.id).length !== 1
  ) {
    failWhoami(
      fail,
      "dure_whoami_strict_agent_id_invalid",
      "strict whoami requires one unique canonical stable agent ID",
      json,
    );
  }
  return agent;
}

/** Prints the Agent this process runs for: its display name, or with --json
 * its stable identity fields, null where nothing says, and how it was found
 * (`source`). `loadRegistry` fails the command when the app's Agent list
 * cannot be read, or with `mayBeAbsent` only when there is one. */
/** Reads the backend's kept name for a single resolved Agent when its lookup
 * did not already ask its backend (direct ID/pane, worktree, legacy session or
 * --strict-session). */
async function withLatestName(agent, { backendOf, requestBackend }) {
  if (!agent?.id) return agent;
  const backend = await Promise.resolve().then(() => backendOf(agent)).catch(() => null);
  if (!backend) return agent;
  const kept = await readAgentNames(backend, [agent.id], { requestBackend, deadlineMs: WHOAMI_NAME_DEADLINE_MS });
  const name = kept?.names.get(agent.id);
  return name !== undefined && name !== agentDisplayName(agent) ? { ...agent, displayName: name } : agent;
}

export async function runWhoamiCommand(opts, {
  loadRegistry,
  fail,
  environment = process.env,
  cwd = process.cwd(),
  callerBackend,
  backendOf = recordedAgentBackend,
  requestBackend,
}) {
  const strict = opts.strictSession !== undefined;
  const lookup = requestBackend ?? requestWithin({ deadlineMs: WHOAMI_NAME_DEADLINE_MS });
  const reg = strict && opts.strictSession !== null ? loadRegistry() : undefined;
  let { agent, source } = strict
    ? { agent: resolveStrictSessionIdentity(reg, opts.strictSession, opts.json, fail), source: "strict_session" }
    : await resolveSelf(opts, { loadRegistry, fail, environment, cwd, callerBackend, backendOf, requestBackend });
  const alreadyRefreshed = source === "caller_agent" ||
    (source === "session" && Boolean(environment.HMUX_SESSION_ID)) ||
    (source === "explicit_agent" && !isDirectIdentity(loadRegistry(), opts.agent)) ||
    source === "legacy_agent";
  if (!alreadyRefreshed) {
    agent = await withLatestName(agent, { backendOf, requestBackend: lookup });
  }
  const displayName = agentDisplayName(agent);
  if (opts.json) {
    process.stdout.write(
      JSON.stringify(
        {
          id: agent.id ?? null,
          displayName,
          name: agent.name,
          project: agent.project ?? null,
          provider: agent.provider ?? null,
          sessionId: agent.sessionId ?? null,
          worktree: agent.worktree ?? null,
          branch: agent.branch ?? null,
          source,
          ...(strict ? { kind: agent.kind } : {}),
        },
        null,
        2,
      ) + "\n",
    );
    return;
  }
  process.stdout.write(displayName + "\n");
}
