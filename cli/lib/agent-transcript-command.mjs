import {
  agentTranscriptFromProvider,
  collectAgentTranscript,
  formatAgentTranscript,
  nativeAgentTranscriptSource,
} from "./agent-transcript.mjs";
import { recordedAgentBackend, requestWithin } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { CommandExit } from "./process-exit.mjs";
import { agentDisplayName, agentPlacement, matchingAgents } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { remoteCloudSession } from "./contracts/remote-cloud.mjs";
import { claudeCloudSession } from "./contracts/claude-cloud.mjs";
import { cloudPushRequest } from "./contracts/cloud-push-request.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { listedNow } from "./listed-agent-names.mjs";
import { resolveRunAgent } from "./run-agent-selection.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { unfinishedLaunch } from "./run-children.mjs";
import { idFits, shortIds } from "./short-id.mjs";

export const TRANSCRIPT_HELP = `dure transcript — copy-ready canonical conversation transcript

Usage:
  dure transcript <agent-or-id> [-n N | --all] [--workspace ID] [--backend ID] [--redact [--project ID] | --json]

Options:
  -n N              Show the last N messages (default 20)
  --all             Show the complete conversation history
  --workspace ID    Select an agent by workspace ID, or its first 6 or more characters,
                    when multiple agents share the same name
  --backend ID      Use a specific backend profile
  --redact          Redact built-in private details and the project's redaction profile
                    locally (text is never sent to another computer to be redacted)
  --project ID      With --redact, select the project redaction profile when not inferred
  --json            Output structured JSON instead of formatted text

The transcript includes conversation turns, agent responses, and tool calls. A chat
session that did not end cleanly shows as "Session ended" with its exit status or the
reason Dure ended it. A Codex Cloud turn whose local connection dropped shows as
"Cloud contact lost" ("kind": "cloud_contact_lost", "code": "cloud_client_lost" with
--json), not as a turn failure. A message the agent has received but not taken up yet,
because it is still busy with work of its own, shows as queued ("held": true with --json).
--workspace helps disambiguate when multiple alive sessions use the same agent name.
Backend transcripts use the agent's backend profile unless --backend is specified.
An Agent the app's list does not hold is found on the backend by its Run name, Agent ID,
Run operation ID or Session ID, as dure runs finds it. With --backend, only an Agent the
app places on that backend counts.`;

const AGENT_CONVERSATION_INSPECT = "agent_conversation.inspect";
const AGENT_CONVERSATION_READ = "agent_conversation.read";
const AGENT_CONVERSATION_READ_CAPABILITY = "agent_conversation.read.v7";
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;

function invalid(message) {
  const error = new Error(message);
  error.code = "agent_transcript_backend_response_invalid";
  throw error;
}

/** Why a Run has no conversation when its launch has not succeeded, or nothing. */
function unlaunchedNote(run, backendId) {
  if (!run || !unfinishedLaunch(run)) return "";
  return ` Its launch has not succeeded (${run.launchState}): see why with ` +
    `${dureCommandLine(["runs", "show", run.agentId, "--backend", backendId])}.`;
}

function inspectBinding(result, agentId, expectedInteractionSessionId, missingNote) {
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
        : `This Agent has no structured conversation transcript.${missingNote}`,
    );
  }
  return binding;
}

/** One listed Agent of a refusal, by the beginnings of its Agent and
 * workspace IDs that tell it from the others, which transcript takes (#2924). */
function listedAgentLine(agent, show) {
  const workspace = agent.runtimeBinding?.workspaceId;
  return `  ${agent.project}/${agentDisplayName(agent)} (${show(agent.id)}${workspace ? ` workspace=${show(workspace)}` : ""})`;
}

/** listedAgentLine for each of `agents`, whole where `short` is false, as
 * with --json, which keeps whole IDs in the refusal it prints as text. */
function listedAgentLines(agents, short) {
  const show = short ? shortIds(agents.flatMap((agent) => [agent.id, agent.runtimeBinding?.workspaceId ?? []])) : (id) => id;
  return agents.map((agent) => listedAgentLine(agent, show)).join("\n");
}

/** The Agent a transcript query names in the app's Agent list, if any, or why
 * the list cannot tell. With `backendId` (--backend), only an Agent the list
 * places on that backend profile is a candidate. A refusal names Agents and
 * workspaces by their beginnings, or whole unless `short`. */
export function listedTranscriptAgent(registry, query, { workspaceId, backendId, short = true } = {}) {
  const named = matchingAgents(registry, query).filter(
    (agent) => backendId === undefined || agentPlacement(agent) === backendId,
  );
  // A workspace typed by its beginning that fits several of theirs selects none.
  const matches = workspaceId === undefined
    ? named
    : named.filter((agent) => idFits(agent.runtimeBinding?.workspaceId, workspaceId));
  if (matches.length === 0 && named.length > 0) {
    return {
      error: `No agent '${query}' found in workspace '${workspaceId}'.\n` +
        `Found ${named.length} agent(s) with that name in other workspaces:\n` +
        listedAgentLines(named, short),
    };
  }
  if (matches.length > 1) {
    return {
      error: `'${query}' matches multiple Agents; use project/name, an Agent ID, or --workspace ID:\n` +
        listedAgentLines(matches, short),
    };
  }
  return { agent: matches[0] };
}

const TRANSCRIPT_NAME_DEADLINE_MS = 2500;

/** Resolves a listed Agent for `dure transcript` under the names its backends
 * keep now (#2690), returning `{ agent, error, registry }`. With `backendId`
 * only that backend is asked; otherwise recorded backends are asked within a
 * short deadline so native transcripts never start or hang on a backend. */
export async function resolveListedTranscriptAgent(registry, query, {
  workspaceId,
  backendId,
  short = true,
  backend,
  backendOf = recordedAgentBackend,
  requestBackend = requestWithin({ deadlineMs: TRANSCRIPT_NAME_DEADLINE_MS }),
} = {}) {
  const now = await listedNow({
    registry,
    selector: query,
    ...(backend !== undefined ? { backend } : { backendOf }),
    requestBackend,
  });
  return { ...listedTranscriptAgent(now, query, { workspaceId, backendId, short }), registry: now };
}

/** The Agent a selector names on the backend, by the same rules as dure runs,
 * with its Run record if it has one. */
async function selectedAgent({ selector, registry, workspaceId, backend, requestBackend, short }) {
  const resolved = await resolveRunAgent({
    selector,
    registry,
    workspaceId,
    backend,
    requestBackend,
    retry: (agentId) => ["transcript", agentId, ...(workspaceId === undefined ? [] : ["--workspace", workspaceId]),
      "--backend", backend.profile.id],
  });
  if (resolved.error) {
    const { code, message, candidates } = resolved.error;
    throw Object.assign(
      // Transcript refuses in text alone, by beginnings, or whole with --json.
      new Error([message ?? code, ...formatRunCandidates(candidates, { short, besides: [selector] })].join("\n")),
      { code },
    );
  }
  return { agentId: (resolved.run ?? resolved.agent).agentId, run: resolved.run };
}

/** The transcript of the Agent `agentId` names exactly, or else of the one
 * `selector` names on the backend. `registry` is the app's Agent list, as
 * loadSessionClientProjection reads it. A refusal names each candidate by
 * the beginning of its ID, or whole unless `short`. */
export async function collectBackendAgentTranscript({
  agentId,
  selector,
  registry,
  workspaceId,
  short = true,
  backend,
  deadlineMs,
  entryLimit,
  expectedInteractionSessionId,
  requestBackend = performBackendProfileRequest,
  signal,
  onProject,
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
  const { agentId: exactAgentId, run } = agentId !== undefined
    ? { agentId }
    : await selectedAgent({
        selector,
        registry,
        workspaceId,
        backend: { ...backend, transportOptions },
        requestBackend,
        short,
      });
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
    unlaunchedNote(run, profile.id),
  );
  onProject?.({
    projectId: inspected.result?.projectionContext?.project?.projectId ?? run?.projectId,
    projectPath: inspected.result?.projectionContext?.project?.rootPath,
  });

  let cloud;
  const transcript = await collectAgentTranscript({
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
      if (request.direction === "tail" && response.result.read?.type === "page") {
        const { place, read: { page } } = response.result;
        const pushRequest = cloudPushRequest(place, page);
        cloud = claudeCloudSession(place, page) ?? remoteCloudSession(place, page) ??
          (pushRequest && { provider: page.binding.providerId });
        if (pushRequest) cloud = { ...cloud, pushRequest };
      }
      return response.result.read;
    },
  });
  return cloud ? { ...transcript, cloud } : transcript;
}

export function formatBackendAgentTranscript(transcript, { json = false, backendId } = {}) {
  const { cloud } = transcript;
  const text = formatAgentTranscript(transcript, { json, backendId });
  if (json || !cloud) return text;
  const asked = cloud.pushRequest ? `${cloud.pushRequest.message}\n\n` : "";
  if (cloud.provider === "antigravity") return `${cloud.message}\n\n${text}`;
  if (!cloud.url) return `${asked}${text}`;
  const status = cloud.status === "working" ? "Working in Claude’s cloud" : cloud.result ?? "Sent";
  return `${status} · [Open in Claude](${cloud.url})\n${cloud.stop}\n\n${asked}${text}`;
}

const PROVIDER_TRANSCRIPT_APP_CAPABILITY = "provider_transcript.read_v1";
const PROVIDER_TRANSCRIPT_RESPONSE_BYTES = 32 * 1024 * 1024;

export async function writeNativeAgentTranscript(
  agent,
  opts,
  { loadServer, requestAppControlRequest, redactText, fail, stdout = process.stdout },
) {
  if (opts.backendSpecified) fail("--backend does not apply to a native CLI transcript.");
  const source = nativeAgentTranscriptSource(agent);
  if (source.kind === "unsupported") {
    fail(`Native transcript export is not supported for provider '${agent.provider}'.`);
  }
  if (source.kind === "remote") {
    fail("Native transcript export is not yet available for remote SSH Agents.");
  }
  if (source.kind === "identity_unavailable") {
    fail("The Agent has no exact provider conversation ID yet. Wait for the conversation identity to be observed and try again.");
  }
  const descriptor = loadServer();
  if (!Array.isArray(descriptor?.capabilities) || !descriptor.capabilities.includes(PROVIDER_TRANSCRIPT_APP_CAPABILITY)) {
    fail("The running Dure app cannot export native transcripts. Restart it on a build that supports provider_transcript.read_v1.");
  }
  try {
    const response = await requestAppControlRequest({
      descriptor,
      path: "/transcript",
      body: { provider: source.provider, conversationId: source.conversationId },
      maxResponseBytes: PROVIDER_TRANSCRIPT_RESPONSE_BYTES,
    });
    const transcript = agentTranscriptFromProvider({
      source,
      entryLimit: opts.all ? null : opts.lines || 20,
      transcript: response.transcript,
    });
    const formatted = formatAgentTranscript(transcript, { json: opts.json });
    stdout.write(opts.redact ? await redactText(formatted, { projectName: agent.project, projectPath: agent.cwd, opts }) : formatted);
  } catch (error) {
    if (error instanceof CommandExit) throw error;
    fail(error instanceof Error ? error.message : String(error));
  }
}
