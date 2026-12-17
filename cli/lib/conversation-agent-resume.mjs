import { realpathSync } from "node:fs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { collectManagedRehostNamed } from "./managed-rehost-named.mjs";
import { collectManagedRehostPreview, recoveryGuidance } from "./managed-rehost-preview.mjs";
import { collectRunAccountSwitch, formatRunAccountSwitch } from "./run-account-switch.mjs";
import { formatRunRecovery } from "./run-recovery.mjs";
import { namedMessage, runCommandLine, withAgentId } from "./run-reference.mjs";

/** How long a session restored after a reboot may take to become idle before
 * it moves to the account that was asked for. */
const RESTORED_IDLE_MS = 120_000;

/** Restarts only the execution host can plan, though its backend can still
 * tell whether the session has ended and switch its account. */
const BACKEND_DECIDES = new Set(["rehost_preview_local_only", "rehost_source_unobserved"]);

/** Whether the name and folder options ask for something other than this
 * Agent in the folder it works in. An SSH backend's paths compare as given. */
function asksForAnother({ name, projectId, projectPath, worktreePath, remote }, observation) {
  const canonical = (path) => {
    if (remote || typeof path !== "string") return path;
    try { return realpathSync.native(path); } catch { return path; }
  };
  const project = observation.projectionContext?.project;
  const workspace = canonical(observation.projectionContext?.workspace?.rootPath);
  return name !== undefined ||
    (projectId !== undefined && projectId !== project?.projectId) ||
    (worktreePath !== undefined && canonical(worktreePath) !== workspace) ||
    (projectPath !== undefined && ![workspace, canonical(project?.rootPath)].includes(canonical(projectPath)));
}

/** Continue a conversation in the Agent that has it (#2385): the same Agent
 * gets a new session, on its own account or the one asked for, and keeps its
 * manager, children, inbox, goal and name. A session that still runs is never
 * stopped for it. This composes the owners of both steps: the restart that
 * `runs resume AGENT` runs, and the account switch, each only for a source
 * that has ended. `agent` is the Agent, with its `selector` when the app's
 * list names it; `asked` are the options only another Agent could follow. */
export async function collectConversationAgentResume({
  conversationId, providerId, agent, asked, account, confirmRestart, backend, requestBackend, native, wait = {},
}) {
  const { agentId } = agent;
  const backendId = backend.profile.id;
  const base = { providerId, conversationId, agentId, ...(agent.selector ? { selector: agent.selector } : {}),
    keepsAgent: true, execution: "not_requested", continuation: {
      apply: ["runs", "resume", "--conversation", conversationId, "--provider", providerId, "--agent", agentId,
        ...(account === undefined ? [] : ["--account", account]), "--confirm-restart", "--backend", backendId, "--json"],
      status: ["runtime", "get", agentId, "--backend", backendId, "--json"],
    } };
  const refuse = (error, details = {}) =>
    ({ ...base, ok: false, state: "refused", execution: "refused", ...details, error });
  const restart = (collect) => collect({ opts: { rest: ["rehost", agentId], confirmRestart }, agentId, onlyIfEnded: true,
    resolveBackend: async () => backend, requestBackend, ...native });
  const switchTo = (options) => collectRunAccountSwitch({ run: { agentId, providerId }, account, backend, requestBackend,
    native, ...options });

  const planned = await restart(collectManagedRehostPreview);
  const { observation, continuation } = planned;
  if (!observation) return { ...base, ok: false, state: "unavailable", error: planned.error };
  if (asksForAnother(asked, observation)) {
    return refuse({ code: "conversation_has_agent", message: `${agentId} has this conversation and goes on with it under ` +
      "its own name, in its own folder. Nothing was started. Leave out --name and the folder options, or add --new-agent " +
      "to start another Agent on the conversation." });
  }
  // Whether another account was asked for, by the owner that compares them.
  const move = account === undefined ? undefined : await switchTo({ observation, confirmRestart: false, onlyIfEnded: true });
  if (move && !move.ok) return refuse(move.error);
  const moves = move !== undefined && move.state !== "unchanged";
  if (!planned.ok && !(moves && BACKEND_DECIDES.has(planned.error.code))) return refuse(planned.error);
  if (moves && continuation?.kind === "runtime_recover") {
    return refuse({ code: "conversation_chat_not_stopped", message: `${agentId} is a Chat Agent that was not stopped, so ` +
      "nothing was started. This moves the same Agent to another account once it is idle: " +
      dureCommandLine(["runs", "switch-account", agentId, "--account", account]) });
  }
  // Hmux proves a Host gone, or finishes a restart it already holds, only on
  // the Agent's own account. The session that starts is this command's own,
  // so it may then move.
  const restores = moves && Boolean(continuation?.sourceHost === "absent" || continuation?.retained);
  const details = moves ? { account: move.accountLabel ?? move.account, moves, restores } : { moves };
  if (!confirmRestart) return { ...base, ...details, ok: true, state: "preview", recovery: planned };
  let switching = { observation, onlyIfEnded: true };
  if (!moves || restores) {
    const recovery = await restart(collectManagedRehostNamed);
    Object.assign(details, { recovery });
    if (!recovery.ok || !moves) {
      return { ...base, ...details, ok: recovery.ok, state: recovery.state ?? "refused",
        execution: recovery.ok ? "completed" : recovery.state ? "unconfirmed" : "refused",
        ...(recovery.ok ? {} : { error: recovery.error }) };
    }
    const restored = await restart(collectManagedRehostPreview);
    if (!restored.observation) return { ...base, ...details, ok: false, state: "restored", error: restored.error };
    switching = { observation: restored.observation, whenIdle: { timeoutMs: RESTORED_IDLE_MS, environment: {}, ...wait } };
  }
  const accountSwitch = await switchTo({ ...switching, confirmRestart });
  return { ...base, ...details, ok: accountSwitch.ok, accountSwitch, execution: accountSwitch.execution,
    state: !accountSwitch.ok && restores ? "restored" : accountSwitch.state,
    ...(accountSwitch.ok ? {} : { error: accountSwitch.error }) };
}

/** What the preview knows of the session that ends here. */
function sourceLine({ recovery, moves }) {
  if (!recovery.ok) return "Only its backend can tell whether its session has ended. Apply refuses one that still runs.";
  return recoveryGuidance(recovery.continuation) ?? (moves ? "Its session has ended, and it moves." : "Its session has ended.");
}

export function formatConversationAgentResume(report) {
  const reference = { agentId: report.agentId, name: report.selector ?? report.agentId,
    selector: report.selector ?? report.agentId, backendId: report.backendProfileId };
  const { accountSwitch, recovery } = report;
  return withAgentId([
    `${report.providerId} conversation ${report.conversationId}: ${report.state}`,
    `Agent: ${reference.name} has this conversation and keeps it`,
    ...(report.state === "preview" ? [
      sourceLine(report),
      `Apply gives the same Agent a new session on ${report.moves ? `account ${report.account}` : "its own account"}. ` +
        "Its manager, children, inbox, goal and name stay. Add --new-agent to start another Agent instead.",
      ...(report.restores ? ["It is restored on its own account first, and moves once it is idle."] : []),
      `Apply: ${dureCommandLine(report.continuation.apply.filter((word) => word !== "--json"))}`,
    ] : []),
    ...(report.state === "restored"
      ? [`It runs again on its own account. It did not move to account ${report.account}.`] : []),
    // The steps that ran say how they went and what continues exactly them.
    ...(accountSwitch ? [formatRunAccountSwitch(accountSwitch, reference)] : [
      ...(report.error ? [`${report.error.remoteCode ?? report.error.code}: ` +
        namedMessage(report.error.message ?? "Resume failed", reference)] : []),
      ...(report.state !== "preview" && recovery?.continuation ? formatRunRecovery(recovery, reference) : []),
    ]),
    ...(report.state === "restored" && !accountSwitch
      ? [`Move it: ${runCommandLine(reference, "switch-account", "--account", report.account)}`] : []),
  ], report).join("\n");
}
