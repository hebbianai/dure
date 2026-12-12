import {
  collectAgentTranscript,
  formatAgentTranscript,
} from "./agent-transcript.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";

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
Backend transcripts use the agent's backend profile unless --backend is specified.`;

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

export async function collectBackendAgentTranscript({
  agentId,
  backend,
  deadlineMs,
  entryLimit,
  expectedInteractionSessionId,
  requestBackend = performBackendProfileRequest,
  signal,
} = {}) {
  if (
    !isDureDomainIdV1(agentId) ||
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
  const inspected = await requestBackend(
    profile,
    {
      operation: AGENT_CONVERSATION_INSPECT,
      requiredCapabilities: [AGENT_CONVERSATION_INSPECT],
      body: { schemaVersion: 1, agentId },
    },
    transportOptions,
  );
  const binding = inspectBinding(
    inspected.result,
    agentId,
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
