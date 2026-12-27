// A task whose place Dure chose goes on here when the cloud surely never took
// it (#4429). The refused agent ends first, so nothing can still send the task
// there, and the same command always finds the same agent here.
import { collectRunRecordRemoval } from "./agent-remove-command.mjs";
import { resolveAgentRunInterface, runDestination } from "./agent-run.mjs";
import { agentSpawnQueryExitCode } from "./agent-spawn-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { chosenPlace, hereKey, refusedStart } from "./contracts/start-place.mjs";
import { CLOUDS, here } from "./run-place.mjs";

/** Codes of a first message that the cloud may have taken all the same. */
const UNANSWERED = new Set(["agent_conversation_turn_unconfirmed", "cloud_turn_failed"]);

function unanswered({ receipt }) {
  const { recovery } = receipt ?? {};
  return (recovery?.stage ?? recovery?.inputs?.stage) === "structured_prompt_delivery" && UNANSWERED.has(recovery.error_code);
}

/** The options of the start here, or undefined when the task may be in the
 * cloud or its agent there couldn't be ended. */
async function startHere(options, choice, removeAgent) {
  const { opts, app, idempotencyKey, providerId, executionProfile } = choice.context;
  const asked = async () => chosenPlace(await choice.ask());
  let destination = await asked();
  let why;
  if (refusedStart(destination)) {
    if (!isDureDomainIdV1(hereKey(idempotencyKey))) return undefined;
    const ended = await removeAgent({ agentId: refusedStart(destination).agentId,
      resolveBackend: async () => options.backend, requestBackend: options.requestBackend ?? performBackendProfileRequest });
    if (!ended.ok) return undefined;
    // Somebody may have sent the task there again before its agent ended.
    destination = await asked();
    const refused = refusedStart(destination);
    if (!refused) return undefined;
    why = { reason: "refused", code: refused.code, executionProfile: refused.executionProfile };
  } else if (destination?.kind === "here" && destination.why.reason !== "planned") {
    // Nothing was planned yet, and by now Dure finds that the cloud can't run it.
    ({ why } = destination);
  } else {
    return undefined;
  }
  const local = { ...opts, cloud: undefined, environmentId: undefined };
  const key = why.reason === "refused" ? hereKey(idempotencyKey) : idempotencyKey;
  return { ...options, ...await resolveAgentRunInterface({ runtime: opts.runtime, ...app, profile: options.backend.profile }),
    idempotencyKey: key, worktree: runDestination(local, { providerId, idempotencyKey: key }).worktree,
    executionProfile, appSelected: opts.account === undefined, placeChoice: { ...choice, destination: here(why), executionProfile } };
}

/** `start` with these options, and once more here when the cloud refuses. */
export async function startWhereTaken(options, start, removeAgent = collectRunRecordRemoval) {
  const { placeChoice: choice, warn = (text) => process.stderr.write(text) } = options;
  // Known from an earlier try with this key: the cloud isn't asked again.
  const first = refusedStart(choice.destination) ? undefined : await start(options);
  if (first && agentSpawnQueryExitCode(first.report) === 0) return first;
  const next = await startHere(options, choice, removeAgent);
  if (next) return start(next);
  if (first && unanswered(first.report)) {
    const cloud = CLOUDS[choice.context.providerId];
    warn(`${cloud} gave no answer, so Dure doesn't know whether it has the task. Check there before you start it again.\n`);
  }
  return first ?? start(options);
}
