import {
  collectAgentTranscript,
  formatAgentTranscript,
} from "./agent-transcript.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentMayRunOn, matchingAgents } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { formatRunCandidates, resolveRunAgent } from "./run-agent-selection.mjs";

export const TRANSCRIPT_HELP = `dure transcript — copy-ready canonical conversation transcript

Usage:
  dure transcript <agent-or-id> [-n N | --all] [--workspace ID] [--backend ID] [--json]

Options:
  -n N              Show the last N messages (default 20)
  --all             Show the complete conversation history
  --workspace ID    Select an agent by workspace ID when multiple agents share the same name
  --backend ID      Use a specific backend profile
  --json            Output structured JSON instead of formatted text

The transcript includes conversation turns, agent responses, and tool calls. A chat
session that did not end cleanly shows as "Session ended" with its exit status or the
reason Dure ended it. A message the agent has received but not taken up yet, because
it is still busy with work of its own, shows as queued ("held": true with --json).
--workspace helps disambiguate when multiple alive sessions use the same agent name.
Backend transcripts use the agent's backend profile unless --backend is specified.
An Agent the app's list does not hold is found on the backend by its Run name, Agent ID,
Run operation ID or Session ID, as dure runs finds it. With --backend, an Agent the app
places on another backend does not count.`;

const AGENT_CONVERSATION_INSPECT = "agent_conversation.inspect";
const AGENT_CONVERSATION_READ = "agent_conversation.read";
const AGENT_CONVERSATION_READ_CAPABILITY = "agent_conversation.read.v7";
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;

function invalid(message) {
  const error = new Error(message);
  error.code = "agent_transcript_backend_response_invalid";
  throw error;
}

function inspectBinding(result, agentId, expectedInteractionSessionId) {
  const binding = record(result) && record(result.binding) ? result.binding : null;
  if (
    !binding ||
    binding.schemaVersion !== 1 ||
    binding.agentId !== agentId ||
    typeof binding.interactionSessionId !== "string" ||
    (expectedInteractionSessionId !== undefined &&
      binding.interactionSessionId !== expectedInteractionSessionId)
  ) {
    invalid(
      binding
        ? "The Agent conversation identity no longer matches this request."
        : "This Agent has no structured conversation transcript.",
    );
  }
  return binding;
}

function listedAgentLine(agent) {
  const workspace = agent.runtimeBinding?.workspaceId;
  return `  ${agent.project}/${agentDisplayName(agent)} (${agent.id}${workspace ? ` workspace=${workspace}` : ""})`;
}

/** The Agent a transcript query names in the app's Agent list, if any, or why
 * the list cannot tell. With `backend`, an Agent the list places on another
 * backend is not a candidate. */
export function listedTranscriptAgent(registry, query, { workspaceId, backend } = {}) {
  const named = matchingAgents(registry, query).filter(
    (agent) => backend === undefined || agentMayRunOn(agent, backend),
  );
  const matches = workspaceId === undefined
    ? named
    : named.filter((agent) => agent.runtimeBinding?.workspaceId === workspaceId);
  if (matches.length === 0 && named.length > 0) {
    return {
      error: `No agent '${query}' found in workspace '${workspaceId}'.\n` +
        `Found ${named.length} agent(s) with that name in other workspaces:\n` +
        named.map(listedAgentLine).join("\n"),
    };
  }
  if (matches.length > 1) {
    return {
      error: `'${query}' matches multiple Agents; use project/name, an Agent ID, or --workspace ID:\n` +
        matches.map(listedAgentLine).join("\n"),
    };
  }
  return { agent: matches[0] };
}

/** The Agent a selector names on the backend, by the same rules as dure runs.
 * `workspaceId`, when given, must be the selected Agent's workspace. */
async function selectedAgentId({ selector, registry, workspaceId, backend, requestBackend }) {
  const resolved = await resolveRunAgent({
    selector,
    registry,
    backend,
    requestBackend,
    retry: (agentId) => ["transcript", agentId, "--backend", backend.profile.id],
  });
  if (resolved.error) {
    const { code, message, candidates } = resolved.error;
    throw Object.assign(
      new Error([message ?? code, ...formatRunCandidates(candidates)].join("\n")),
      { code },
    );
  }
  const selected = resolved.run ?? resolved.agent;
  if (workspaceId !== undefined && selected.workspaceId !== workspaceId) {
    throw Object.assign(
      new Error(`No agent '${selector}' found in workspace '${workspaceId}'.`),
      { code: "run_not_found" },
    );
  }
  return selected.agentId;
}

/** The transcript of the Agent `agentId` names exactly, or else of the one
 * `selector` names on the backend. `registry` is the app's Agent list. */
export async function collectBackendAgentTranscript({
  agentId,
  selector,
  registry,
  workspaceId,
  backend,
  deadlineMs,
  entryLimit,
  expectedInteractionSessionId,
  requestBackend = performBackendProfileRequest,
  signal,
} = {}) {
  if (
    (agentId === undefined
      ? typeof selector !== "string" || selector === ""
      : !isDureDomainIdV1(agentId)) ||
    (expectedInteractionSessionId !== undefined &&
      !isDureDomainIdV1(expectedInteractionSessionId))
  ) {
    invalid("The Agent transcript identity is invalid.");
  }
  if (backend?.error) throw backend.error;
  const profile = backend?.profile;
  if (!profile) invalid("No backend profile is available for this Agent.");

  const transportOptions = {
    ...backend.transportOptions,
    ...(deadlineMs === undefined ? {} : { deadlineMs }),
    maxResponseBytes: MAX_RESPONSE_BYTES,
    signal,
  };
  const exactAgentId =
    agentId ??
    (await selectedAgentId({
      selector,
      registry,
      workspaceId,
      backend: { ...backend, transportOptions },
      requestBackend,
    }));
  const inspected = await requestBackend(
    profile,
    {
      operation: AGENT_CONVERSATION_INSPECT,
      requiredCapabilities: [AGENT_CONVERSATION_INSPECT],
      body: { schemaVersion: 1, agentId: exactAgentId },
    },
    transportOptions,
  );
  const binding = inspectBinding(
    inspected.result,
    exactAgentId,
    expectedInteractionSessionId,
  );

  return collectAgentTranscript({
    agentId: binding.agentId,
    providerId: binding.providerId,
    interactionSessionId: binding.interactionSessionId,
    entryLimit,
    readPage: async (request) => {
      const response = await requestBackend(
        profile,
        {
          operation: AGENT_CONVERSATION_READ,
          requiredCapabilities: [AGENT_CONVERSATION_READ_CAPABILITY],
          body: request,
        },
        transportOptions,
      );
      if (!record(response.result) || !("read" in response.result)) {
        invalid("The Agent transcript read response is invalid.");
      }
      return response.result.read;
    },
  });
}

export function formatBackendAgentTranscript(transcript, { json = false } = {}) {
  return formatAgentTranscript(transcript, { json });
}
