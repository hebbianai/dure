import { randomUUID } from "node:crypto";
import { collectAgentRuntimeCommand } from "./agent-runtime-command.mjs";
import { collectManagedRehostNamed, MANAGED_REHOST_RUNNING_GUIDANCE } from "./managed-rehost-named.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { formatManagedRecoveryCommands } from "./managed-rehost-preview.mjs";
import { nativeTargetExited } from "./managed-rehost-source-host.mjs";
import { readRegisteredAccountProfiles, registeredAccountUnavailableMessage } from "./registered-account-profiles.mjs";
import { agentRuntimeRestartableClosedSource, agentRuntimeSourceUnavailableReason } from "./contracts/agent-runtime.mjs";
import { isSourceBusyRefusal, refusalLabel, withSourceBusyGuidance } from "./runtime-source-busy.mjs";

/** Prepare an exact invocation of the existing UI/backend transition. This
 * adapter owns no credential registry or retry policy; `native` reaches the
 * local Hmux only to restart a target that exited as it started. */
export async function collectRunAccountSwitch({
  run, observation, account, confirmRestart, backend, requestBackend, native = {},
}) {
  // A stopped close is restarted from its retained source with the selected
  // account; the backend resumes that source's conversation, as in the app.
  const closed = agentRuntimeRestartableClosedSource(observation);
  const source = closed ? undefined : observation.receipt;
  const mode = closed?.interactionProfile ?? source?.authority?.interactionProfile;
  const sourceRevision = closed?.selectionRevision ?? source?.selectionRevision;
  // What Apply restarts: a stable source's provider process, which takes the
  // background work it started with it, or a stopped close's retained source.
  const sourceState = closed ? "stopped" : observation.state === "stable" ? "running" : undefined;
  const base = { agentId: run.agentId, providerId: run.providerId, account,
    conversationId: closed ? null : source?.providerConversationRef, execution: "not_requested",
    ...(sourceState ? { source: sourceState } : {}) };
  const failure = (code, message) => ({ ...base, ok: false, error: { code, message } });
  if (closed ? observation.projectionContext?.agent?.providerId !== run.providerId
    : observation.state !== "stable" || source.providerId !== run.providerId ||
      !["native_cli", "structured_protocol"].includes(mode) ||
      typeof source.providerConversationRef !== "string" || !source.providerConversationRef.trim()) {
    return failure("account_switch_source_unavailable", observation.state === "stable"
      ? "Account switching requires an exact provider conversation, and this runtime has none to preserve."
      : `Account switching requires a stable or stopped runtime. ${agentRuntimeSourceUnavailableReason(observation)}`);
  }
  let credentialGeneration;
  let accountAgentRan;
  if (account !== "default") {
    const profiles = await readRegisteredAccountProfiles({ providerId: run.providerId, backend, requestBackend });
    if (!profiles) {
      return failure("account_switch_profiles_invalid", "The backend returned invalid credential profile handles.");
    }
    const matches = profiles.filter((profile) => profile.referenceId === account);
    if (matches.length !== 1) {
      return failure("account_switch_account_unavailable", registeredAccountUnavailableMessage({
        providerId: run.providerId, account, profiles, backendId: backend.profile.id }));
    }
    credentialGeneration = matches[0].credentialGeneration;
    // Read before the switch, which makes it a login an Agent ran on.
    accountAgentRan = matches[0].agentRan;
  }
  const requestId = randomUUID();
  const target = mode === "native_cli" ? "terminal" : "chat";
  // A provider's one-time notices are dialogs in its terminal.
  const firstAgent = target === "terminal" && typeof accountAgentRan === "boolean" ? { accountAgentRan } : {};
  const start = ["runtime", "switch", run.agentId, target, "--account", account,
    ...(credentialGeneration ? ["--credential-generation", credentialGeneration] : []),
    "--expected-revision", String(sourceRevision), "--idempotency-key", requestId,
    "--backend", backend.profile.id, "--json"];
  const prepared = { ...base, ...firstAgent, ok: true, state: "preview", continuation: {
    requestId, start, retry: [...start],
    status: ["runtime", "get", run.agentId, "--backend", backend.profile.id, "--json"],
  } };
  if (!confirmRestart) return prepared;
  const report = await collectAgentRuntimeCommand({
    args: ["switch", run.agentId, target], account, credentialGeneration,
    expectedRevision: sourceRevision, requestId,
    resolveBackend: async () => backend, requestBackend,
  });
  // Busy is refused before admission: nothing changed, and the same retry
  // command remains valid once the session is idle.
  if (isSourceBusyRefusal(report.error)) {
    return { ...prepared, ok: false, state: "refused", execution: "refused",
      error: withSourceBusyGuidance(report.error, run.providerId, mode) };
  }
  // A target that did not start parks the switch for repair: its source is
  // stopped and nothing runs until resume restarts the Agent as it was.
  if (report.error?.remoteCode === "agent_runtime_repair_required") {
    return { ...prepared, ok: false, state: "exited", execution: "failed",
      error: { ...report.error, message: "The provider did not start on the new account, so nothing is running now. " +
        "Resume restarts this Agent on its previous account with the same conversation; switch again once it runs." },
      continuation: { ...prepared.continuation, resume: resumeCommand(run.agentId, backend) } };
  }
  if (!report.ok) return { ...prepared, ok: false, state: "unconfirmed", execution: "unconfirmed", error: report.error };
  const receipt = report.result.receipt;
  // The backend binds a stopped source's successor to that source's
  // conversation; the CLI cannot observe it before the restart.
  if (receipt.providerId !== run.providerId || (closed
    ? receipt.selectionRevision <= sourceRevision
    : receipt.providerConversationRef !== source.providerConversationRef)) {
    return { ...prepared, ok: false, state: "unconfirmed", execution: "unconfirmed",
      error: { code: "account_switch_receipt_mismatch", message: "Inspect the retained status command; the requested conversation was not confirmed." } };
  }
  const completed = { ...prepared, state: "completed", execution: "completed",
    conversationId: receipt.providerConversationRef ?? null, result: report.result };
  // The backend commits a Terminal target whose provider exited as it started,
  // so recovery can resume it; without an app nothing else would. Restart it
  // once through the same recovery as runs resume --confirm-restart. Only the
  // local Hmux can show that exit.
  if (target !== "terminal" || backend.profile.transport?.kind !== "local" ||
      !await nativeTargetExited({ receipt, command: native.command, run: native.run })) {
    return completed;
  }
  const restart = await collectManagedRehostNamed({
    opts: { rest: ["rehost", run.agentId], confirmRestart: true }, agentId: run.agentId,
    resolveBackend: async () => backend, requestBackend, ...native,
  });
  // A provider that cannot start on this account exits again; never call that running.
  const exitedAgain = restart.ok && await nativeTargetExited({
    receipt: restart.publicationResult?.receipt, command: native.command, run: native.run });
  const error = exitedAgain ? { code: "account_switch_target_exited",
    message: "The provider exited again as it started on the new account. Check that account's sign-in in Dure's account settings, then resume." }
    : restart.error;
  return { ...completed, ok: restart.ok && !exitedAgain, targetExited: true, restart,
    ...(restart.ok && !exitedAgain ? {} : { state: restart.state === "running" ? "running" : "exited", error,
      continuation: { ...completed.continuation, resume: resumeCommand(run.agentId, backend) } }) };
}

const resumeCommand = (agentId, backend) =>
  ["runs", "resume", agentId, "--confirm-restart", "--backend", backend.profile.id, "--json"];

/** The switch committed; only a restart that did not finish needs its own commands. */
function restartLines(report) {
  if (report.ok) return ["The provider exited as it started on the new account; restarted the same conversation."];
  // A restart Hmux still holds has its own Finish; resume continues any other.
  return report.state === "running"
    ? [MANAGED_REHOST_RUNNING_GUIDANCE, ...formatManagedRecoveryCommands(report.restart.continuation)]
    : ["The provider exited as it started on the new account, and nothing is running now.",
      `Resume: ${dureCommandLine(report.continuation.resume)}`];
}

/** Said when the selected account is one no Agent ran on through Dure yet:
 * its provider may open on a one-time notice that waits for a person. */
const firstAgentLine = (report) =>
  `The new session may open on a one-time provider notice; check it with dure read ${report.agentId} before sending.`;

/** What a preview's Apply does to its source, by `report.source`. */
const SOURCE_PREVIEW = {
  stopped: "This Agent is stopped. Apply restarts it with this account and its retained conversation.",
  running: "Apply restarts this Agent's provider process with this account and the same conversation. " +
    "Background work the session started (shells, subagents or workflows) ends with the old process " +
    "and is not resumed, so let it finish before you apply.",
};

export function formatRunAccountSwitch(report) {
  return [
    `${report.agentId}: account ${report.account} (${report.state ?? "unavailable"})`,
    ...(report.state === "preview" && SOURCE_PREVIEW[report.source] ? [SOURCE_PREVIEW[report.source]] : []),
    ...(report.state === "completed" && report.conversationId ? [`Conversation: ${report.conversationId}`] : []),
    ...(["preview", "completed"].includes(report.state) && report.accountAgentRan === false ? [firstAgentLine(report)] : []),
    ...(report.error ? [`${refusalLabel(report.error)}: ${report.error.message ?? "Account switch failed"}`] : []),
    ...(report.restart ? restartLines(report) : []),
    ...(report.continuation?.resume && !report.restart ? [
      `Resume: ${dureCommandLine(report.continuation.resume)}`,
      `Status: ${dureCommandLine(report.continuation.status)}`,
    ] : []),
    ...(report.continuation && !report.continuation.resume && !report.restart ? [
      `${report.state === "preview" ? "Apply" : "Retry"}: ${dureCommandLine(report.continuation.start)}`,
      `Status: ${dureCommandLine(report.continuation.status)}`,
      report.state === "refused"
        ? "Retry this exact command once the session is idle; do not repeat a name-based switch."
        : "After an uncertain response, inspect status and retain the exact retry command; do not repeat a name-based switch.",
    ] : []),
  ].join("\n");
}
