import { backendProfileId, matchingAgents } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import {
  AGENT_SPAWN_PARENT_AGENT_CAPABILITY,
  AGENT_SPAWN_PARENT_CLAIM_CAPABILITY,
  AGENT_SPAWN_PARENT_LINK_CAPABILITY,
} from "./agent-spawn-query.mjs";
import {
  reportedSpawnParent,
  validSpawnParent,
  validSpawnParentAgent,
  validSpawnParentClaim,
  validSpawnParentClient,
} from "./contracts/spawn-parent.mjs";
import { appBackendContext } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { CLIENT_OUTBOX_CAPABILITY } from "./client-outbox-send.mjs";
import { CLIENT_LINK_CAPABILITY } from "./profile-messages-command.mjs";

class RunParentError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "RunParentError";
    this.code = code;
  }
}

function fail(code, message) {
  throw new RunParentError(code, message);
}

/** The calling agent as a parent is named when reading its Runs: its Agent,
 * or its exact Session (callerClaim). */
export function callerParent(environment = process.env) {
  const claim = callerClaim(environment);
  return claim && reportedSpawnParent(claim);
}

/** Whether the backend records this parent claim: as a claim, or as the
 * Session link or Agent an older backend records it as. */
function backendRecordsParent(backend, claim) {
  const capabilities = backend?.profile?.expected?.capabilities ?? [];
  if (capabilities.includes(AGENT_SPAWN_PARENT_CLAIM_CAPABILITY)) return true;
  return capabilities.includes(validSpawnParentAgent(reportedSpawnParent(claim))
    ? AGENT_SPAWN_PARENT_AGENT_CAPABILITY
    : AGENT_SPAWN_PARENT_LINK_CAPABILITY);
}

function localBackend(backend) {
  return backend?.profile?.transport?.kind === "local";
}

/** The one Agent an Agent name, project/name, Agent ID or Session ID names in
 * the app's Agent list. With `exactAgentId`, an exact Agent ID the list does
 * not name, or names while it is unavailable, is that Agent (`{ id }`), for a
 * caller whose backend confirms it. A refusal is coded `<code>_not_found` or
 * `<code>_ambiguous`, and names `alternative`, another way to say it, when
 * there is one. */
export function registryAgent(selector, registry, { code = "run_parent", alternative, exactAgentId = false } = {}) {
  const listed = registry?.state === "available" ? matchingAgents(registry, selector) : [];
  if (listed.length === 0 && exactAgentId && isDureDomainIdV1(selector)) return { id: selector };
  if (registry?.state !== "available") {
    fail(
      `${code}_not_found`,
      `The app's Agent list is unavailable to resolve ${selector}.${alternative ? ` Use ${alternative}.` : ""}`,
    );
  }
  if (listed.length !== 1) {
    fail(
      listed.length === 0 ? `${code}_not_found` : `${code}_ambiguous`,
      listed.length === 0
        ? `No Agent matches ${selector}. List Agents with dure ls${alternative ? `, or use ${alternative}` : ""}.`
        : `${listed.length} Agents match ${selector}. Use an Agent ID${alternative ? `, or ${alternative}` : ""}.`,
    );
  }
  return listed[0];
}

/** What the app's Agent list says about the agent an Agent name,
 * project/name, Agent ID or Session ID names on this backend (a parent
 * claim): a Chat agent's Agent ID, or a terminal agent's Agent ID with the
 * Session the list shows it in. The list may not have followed a rehost yet,
 * so a backend that takes claims records the Session from its own binding. */
function registryParentClaim(selector, registry, backend) {
  const agent = registryAgent(selector, registry, { alternative: "--parent SESSION_ID --parent-workspace ID" });
  const mismatch = () => fail(
    "run_parent_backend_mismatch",
    `${selector} runs on another backend. A parent must run on the same backend as its child.`,
  );
  // A Chat agent is linked by its Agent ID: its current runtime is a
  // conversation, so any terminal binding it still carries is not where it
  // runs now.
  const chat = agent.interactionProfile;
  const parentAgent = { agentId: agent.id };
  if (chat?.kind === "structured_protocol" && validSpawnParentAgent(parentAgent)) {
    if (chat.backendProfileId !== backendProfileId(backend)) mismatch();
    return parentAgent;
  }
  const binding = agent.runtimeBinding;
  const session = { sessionId: binding?.sessionId, workspaceId: binding?.workspaceId };
  if (!validSpawnParent(session)) {
    fail("run_parent_not_found", `${selector} has no terminal Session or chat runtime to link to.`);
  }
  const source = backend?.profile?.transport?.kind === "ssh" ? "ssh" : "local";
  if (binding.source !== source || binding.hostId !== backendProfileId(backend)) mismatch();
  return validSpawnParentAgent(parentAgent) ? { ...parentAgent, session } : { session };
}

/** Resolve an Agent name, project/name, Agent ID or Session ID through the
 * app's Agent list to the exact Session it runs in on this backend, or to
 * the Agent itself when it is a Chat agent with no terminal Session. */
export function registryParent(selector, registry, backend) {
  return reportedSpawnParent(registryParentClaim(selector, registry, backend));
}

/**
 * Decide which agent a new Run records as its parent.
 * - --no-parent records none.
 * - --parent names one explicitly, and fails when it can't be recorded.
 * - Otherwise the calling agent is recorded when this process runs inside
 *   one on the local backend and the backend supports the link: a Chat
 *   agent by its Agent ID, a terminal agent by its own Session.
 * Returns { parent, source }, where parent is the parent claim to send
 * ({ agentId?, session? }), or undefined when none is sent. A backend with
 * agent_spawn.parent_claim.v1 records the claimed Agent with the Session
 * its own binding names, and a claimed Session with the one Agent bound to
 * it.
 */
export function resolveRunParent({
  selector,
  workspaceId,
  noParent = false,
  environment = process.env,
  registry,
  backend,
}) {
  // An unreachable backend fails the Run itself with its own error.
  if (noParent || backend?.error) return { parent: undefined, source: "none" };
  if (selector !== undefined) {
    const parent = workspaceId !== undefined
      ? { session: { sessionId: selector, workspaceId } }
      : registryParentClaim(selector, registry, backend);
    if (!validSpawnParentClaim(parent)) {
      fail("run_parent_invalid", "The parent Session or workspace ID is invalid.");
    }
    if (!backendRecordsParent(backend, parent)) {
      fail(
        "run_parent_unsupported",
        "The selected backend can't record a parent link. Update Dure on that host, or drop --parent.",
      );
    }
    return { parent, source: "explicit" };
  }
  const caller = callerClaim(environment);
  // The Hmux Session or Agent in this environment belongs to this machine's
  // backend, so it is a parent only for Runs on the local backend.
  if (!caller || !localBackend(backend)) return { parent: undefined, source: "none" };
  if (!backendRecordsParent(backend, caller)) {
    return { parent: undefined, source: "unsupported" };
  }
  return { parent: caller, source: caller.agentId !== undefined ? "caller_agent" : "caller_session" };
}

/**
 * The parent a new Run records, as resolveRunParent decides it, or, for a
 * Run on a remote backend that this computer's agents may reach
 * (`client_outbox.v1`, #1799), the calling agent of this computer, as this
 * computer's own backend names it (`client_link.client`), which the Run
 * records as `parentClient`. Nothing is recorded here: the agent is
 * introduced to that backend (introduceCaller) only once the backend started
 * the Run. When this computer's backend can't name it, the Run records no
 * parent, as before.
 */
export async function resolveRunParentAcrossBackends(options, { identify = identifyCaller } = {}) {
  const resolved = resolveRunParent(options);
  if (resolved.parent !== undefined || options.noParent || options.selector !== undefined) return resolved;
  const caller = callerClaim(options.environment ?? process.env);
  if (!caller || !recordsClientParents(options.backend)) return resolved;
  const client = await identify({ caller });
  return client ? { parent: client, source: "caller_client" } : resolved;
}

function recordsClientParents(backend) {
  return backend?.profile?.transport?.kind === "ssh" &&
    (backend.profile.expected?.capabilities ?? []).includes(CLIENT_OUTBOX_CAPABILITY);
}

/** This computer as remote backends know it and the calling agent, as this
 * computer's own backend names them: `{ clientId, agentId }`, or undefined
 * when it can't. Nothing is recorded. */
export async function identifyCaller({ caller }, local = {}) {
  return askLocalBackend("client_link.client", { schemaVersion: 1, agent: caller }, local);
}

/** Introduces an agent of this computer to the backend `profileId` reaches,
 * which a consent of the `introduced` scope then opens up; only once that
 * backend started a Run of the agent's. `{ clientId, agentId }`, or
 * undefined when this computer's backend can't. */
export async function introduceCaller({ profileId, caller }, local = {}) {
  return askLocalBackend("client_link.introduce", { schemaVersion: 1, profileId, agent: caller }, local);
}

async function askLocalBackend(operation, body, { backend = appBackendContext, request = performBackendProfileRequest } = {}) {
  const local = await backend();
  if (local.error || !(local.profile?.expected?.capabilities ?? []).includes(CLIENT_LINK_CAPABILITY)) return undefined;
  try {
    const { result } = await request(local.profile, {
      operation,
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
      body,
    }, local.transportOptions);
    const client = { clientId: result?.clientId, agentId: result?.agentId };
    return validSpawnParentClient(client) ? client : undefined;
  } catch {
    return undefined;
  }
}
