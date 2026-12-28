// A task whose place Dure chose goes on here when the cloud surely never took
// it (#4429). The refused agent ends first, so nothing can still send the task
// there, and the same command always finds the same agent here.
import { collectRunRecordRemoval } from "./agent-remove-command.mjs";
import { resolveAgentRunInterface, runDestination } from "./agent-run.mjs";
import { agentSpawnErrorReport, agentSpawnQueryExitCode } from "./agent-spawn-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { cloudStep } from "./cloud-steps.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { chosenPlace, hereKey, refusedStart } from "./contracts/start-place.mjs";
import { requestChildResultPolicy } from "./run-child-results.mjs";
import { CLOUDS, here } from "./run-place.mjs";

/** Failures of a first message that say nothing about where it is. The others
 * name a step or a reason, and their own words follow. */
const UNANSWERED = new Set([undefined, null, "agent_conversation_turn_unconfirmed", "cloud_turn_failed"]);

/** What to say after a start that Dure can't prove refused; undefined when the
 * cloud surely wasn't sent anything, or the failure's own guidance says it. */
function unknownOutcome({ action, receipt }, cloud, executionProfile) {
  const recovery = receipt?.recovery;
  const stage = recovery?.stage ?? recovery?.inputs?.stage;
  if (action !== "apply" || (receipt && stage !== "structured_prompt_delivery")) return undefined;
  const code = recovery?.error_code;
  if (cloudStep(code, executionProfile)) return undefined;
  return `${UNANSWERED.has(code) ? `${cloud} gave no answer, so Dure doesn't know` : "Dure doesn't know"} whether ` +
    `${UNANSWERED.has(code) ? "it" : cloud} has the task. Check there before you start it again.`;
}

/** `{ next }`, the options of the start here; `{ kept }`, why a refused task
 * couldn't go on; or nothing when Dure can't tell that it was refused. */
async function startHere(options, choice, removeAgent) {
  const { opts, app, idempotencyKey, providerId, executionProfile } = choice.context;
  const { backend, requestBackend = performBackendProfileRequest } = options;
  const cloud = CLOUDS[providerId];
  const again = `Run the same command with --idempotency-key ${idempotencyKey} to go on.`;
  const asked = async () => chosenPlace(await choice.ask());
  const destination = await asked();
  const refused = refusedStart(destination);
  let why;
  if (refused) {
    if (!isDureDomainIdV1(hereKey(idempotencyKey))) {
      return { kept: { code: "agent_spawn_request_invalid",
        message: `${cloud} refused the task, and its key is too long for a second start. Run it again with a shorter --idempotency-key.` } };
    }
    // The lead hears of the agent that has the task, not of this one's end.
    if (options.parent) {
      await requestChildResultPolicy({ backend, requestBackend, operationId: refused.operationId, notify: "none" }).catch(() => {});
    }
    const ended = await removeAgent({ agentId: refused.agentId, resolveBackend: async () => backend, requestBackend });
    if (!ended.ok) {
      return { kept: { code: ended.error?.code ?? "agent_stop_failed", message: `${cloud} refused the task, but Dure couldn't end the agent ` +
        `that waited for it there, so nothing was started here: ${ended.error?.message ?? "no reason was given."} ${again}` } };
    }
    // Somebody may have sent the task there again before its agent ended.
    const now = await asked();
    if (!refusedStart(now)) {
      return { kept: { code: "agent_run_start_pending", message: now
        ? `The task was sent to ${cloud} again meanwhile, so nothing was started here. Check there first.`
        : `${cloud} refused the task, but Dure couldn't check that once more, so nothing was started here. ${again}` } };
    }
    why = { reason: "refused", code: refused.code, executionProfile: refused.executionProfile };
  } else if (destination?.kind === "here" && destination.why.reason !== "planned") {
    // Nothing was planned yet, and by now Dure finds that the cloud can't run it.
    ({ why } = destination);
  } else {
    return {};
  }
  const local = { ...opts, cloud: undefined, environmentId: undefined };
  const key = refused ? hereKey(idempotencyKey) : idempotencyKey;
  return { next: { ...options, ...await resolveAgentRunInterface({ runtime: opts.runtime, ...app, profile: backend.profile }),
    idempotencyKey: key, worktree: runDestination(local, { providerId, idempotencyKey: key }).worktree,
    executionProfile, appSelected: opts.account === undefined, placeChoice: { ...choice, destination: here(why), executionProfile } } };
}

/** `start` with these options, and once more here when the cloud refuses. */
export async function startWhereTaken(options, start, removeAgent = collectRunRecordRemoval) {
  const { placeChoice: choice, backend, warn = (text) => process.stderr.write(text) } = options;
  // Known from an earlier try with this key: the refused start isn't sent
  // again, which would also overwrite why it was refused.
  const first = refusedStart(choice.destination) ? undefined : await start(options);
  if (first && agentSpawnQueryExitCode(first.report) === 0) return first;
  const { next, kept } = await startHere(options, choice, removeAgent);
  if (next) return start(next);
  if (first) {
    const said = kept?.message ?? unknownOutcome(first.report, CLOUDS[choice.context.providerId], options.executionProfile);
    if (said) warn(`${said}\n`);
    return first;
  }
  const { code, message } = kept ?? { code: "agent_run_start_pending",
    message: "Dure couldn't check this start again, so nothing was started. Run the same command again." };
  return { report: agentSpawnErrorReport("preview", code, Date.now(), 0, { message, profileId: backend.profile.id }), presentationProject: null };
}
