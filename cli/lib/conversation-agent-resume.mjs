import { realpathSync } from "node:fs";
import { posix, win32 } from "node:path";
import { dureCommandLine } from "./dure-command-line.mjs";
import { collectManagedRehostNamed } from "./managed-rehost-named.mjs";
import { collectManagedRehostPreview, recoveryGuidance } from "./managed-rehost-preview.mjs";
import { SHARE_CONVERSATIONS_FLAG, sharingLines } from "./account-conversation-sharing.mjs";
import { SHARING_NOT_AGREED } from "./contracts/conversation-sharing-refusal.mjs";
import { CONVERSATION_WRITER_REASONS } from "./contracts/conversation-writer-reasons.mjs";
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
 * Agent in the folder it works in. `--path` names a project by any folder in
 * it. An SSH backend's paths compare as given. */
function asksForAnother({ name, projectId, projectPath, worktreePath, remote }, observation) {
  const canonical = (path) => {
    if (remote || typeof path !== "string") return path;
    try { return realpathSync.native(path); } catch { return path; }
  };
  const within = (root, path) => {
    if (typeof root !== "string") return false;
    const paths = /^(?:[A-Za-z]:|\\\\)/u.test(root) ? win32 : posix;
    const relative = paths.relative(root, path);
    return !paths.isAbsolute(relative) && relative.split(paths.sep)[0] !== "..";
  };
  const project = observation.projectionContext?.project;
  const workspace = canonical(observation.projectionContext?.workspace?.rootPath);
  return name !== undefined ||
    (projectId !== undefined && projectId !== project?.projectId) ||
    (worktreePath !== undefined && canonical(worktreePath) !== workspace) ||
    (projectPath !== undefined && ![workspace, canonical(project?.rootPath)].some((root) => within(root, canonical(projectPath))));
}

/** The session a stable terminal Agent is bound to. */
const boundSession = (observation) => observation?.receipt?.authority?.authority?.binding?.sessionId;

/** The command that continues a conversation in exactly this Agent. It refuses
 * one that still runs, so it is safe to print for any Agent. */
export const conversationAgentArgs = ({ conversationId, providerId, agentId, account }) =>
  ["runs", "resume", "--conversation", conversationId, "--provider", providerId, "--agent", agentId,
    ...(account === undefined ? [] : ["--account", account])];

/** Continue a conversation in the Agent that has it (#2385): the same Agent
 * gets a new session, on its own account or the one asked for, and keeps its
 * manager, children, inbox, goal and name. A session that still runs is never
 * stopped for it. This composes the owners of both steps: the restart that
 * `runs resume AGENT` runs, and the account switch, each only for a source
 * that has ended. `agent` is the Agent, with its `selector` when the app's
 * list names it; `asked` are the options only another Agent could follow.
 * `runningElsewhere` are the sessions that run the conversation now and aren't
 * this Agent's terminal, each with the Agents bound to it. With `retry` (the Apply that names this Agent) an Agent that
 * already runs as asked is the answer, not a refusal. `claimed` says that only
 * the caller's word makes it this Agent's conversation, and `recorded` that the
 * backend knows it. */
export async function collectConversationAgentResume({
  conversationId, providerId, agent, asked, account, runningElsewhere = [], retry = false, claimed = false, recorded = true, confirmRestart, shareConversations, backend, backendProfileId,
  requestBackend, native, wait = {},
}) {
  const { agentId } = agent;
  const backendId = backend.profile.id;
  const base = { providerId, conversationId, agentId, ...(agent.selector ? { selector: agent.selector } : {}),
    ...(backendProfileId ? { backendProfileId } : {}), keepsAgent: true, ...(claimed ? { claimed } : {}), execution: "not_requested", continuation: {
      apply: [...conversationAgentArgs({ conversationId, providerId, agentId, account }),
        "--confirm-restart", "--backend", backendId, "--json"],
      status: ["runtime", "get", agentId, "--backend", backendId, "--json"],
    } };
  // `next` is what helps instead: a `runs` action on this Agent.
  const refuse = (error, next) =>
    ({ ...base, ok: false, state: "refused", execution: "refused", ...(next ? { next } : {}), error });
  const switchInstead = ["switch-account", "--account", account ?? "ACCOUNT"];
  const restart = (collect) => collect({ opts: { rest: ["rehost", agentId], confirmRestart }, agentId, onlyIfEnded: true, conversationId,
    resolveBackend: async () => backend, requestBackend, ...native });
  // An interruption before a switch is sent sends none.
  const switchTo = (options) => collectRunAccountSwitch({ run: { agentId, providerId }, account, backend, requestBackend,
    native, shareConversations, signal: wait.signal, ...options });

  const planned = await restart(collectManagedRehostPreview);
  if (planned.supersededBy) return { ...refuse(planned.error), supersededBy: planned.supersededBy,
    continuation: { status: base.continuation.status } };
  const { observation, continuation } = planned;
  if (!observation) return { ...base, ok: false, state: "unavailable", error: planned.error };
  if (asksForAnother(asked, observation)) {
    return refuse({ code: "conversation_has_agent", message: `${agentId} has this conversation and goes on with it under ` +
      "its own name, in its own folder. Nothing was started. Leave out --name and the folder options, or add --new-agent " +
      "to start another Agent on the conversation." });
  }
  // Hmux may still hold a restart of this Agent whose session isn't its yet,
  // and a Chat Agent's own session is not bound as a terminal's is.
  const others = runningElsewhere.filter(({ agentIds }) => agentIds.length > 0 || continuation?.kind !== "runtime_recover");
  if (others.length > 0 && !continuation?.retained) {
    return refuse({ code: "conversation_session_running", message: `Another session still runs this conversation ` +
      `(${others.map(({ sessionId }) => sessionId).join(", ")}), so nothing was started.` });
  }
  // A stopped Agent restarts on the conversation its stop kept, and here it
  // kept none, though its session's record names this one.
  if (continuation?.kind === "runtime_restart" && !recorded) {
    return refuse({ code: "conversation_agent_stopped", message: `${agentId} ran this conversation, but it was stopped before ` +
      "the backend recorded that, so a restart would not go on with it. Nothing was started. Add --new-agent to continue it " +
      "in another Agent." });
  }
  // The backend recorded no conversation of it, or an older one: the restart
  // on its own account tells it this one, and it can then move the Agent.
  const unrecorded = observation.state === "stable" && observation.receipt.providerConversationRef !== conversationId;
  const known = unrecorded ? { ...observation, receipt: { ...observation.receipt, providerConversationRef: conversationId } }
    : observation;
  // Whether another account was asked for, by the owner that compares them.
  const move = account === undefined ? undefined : await switchTo({ observation: known, confirmRestart: false, onlyIfEnded: true });
  // An Agent that is hibernated or between two runtimes moves once it runs.
  if (move && !move.ok) return refuse(move.error, planned.ok && continuation.kind ? ["resume"] : undefined);
  const moves = move !== undefined && move.state !== "unchanged";
  // Agreed to before anything starts, also before a restore on its own account.
  const sharing = move?.sharesConversations;
  if (sharing) {
    base.sharesConversations = sharing;
    base.continuation.apply.splice(base.continuation.apply.indexOf("--confirm-restart") + 1, 0, SHARE_CONVERSATIONS_FLAG);
    if (confirmRestart && !shareConversations) {
      return { ...base, ok: false, state: "refused", execution: "refused", error: { code: SHARING_NOT_AGREED,
        message: `Nothing was started. --confirm-restart does not agree to this; ${SHARE_CONVERSATIONS_FLAG} does.` } };
    }
  }
  if (!planned.ok && !(moves && !unrecorded && BACKEND_DECIDES.has(planned.error.code))) {
    const running = planned.error.code === "rehost_source_running";
    if (running && retry && !moves) return { ...base, moves, ok: true, state: "unchanged", execution: "not_needed" };
    if (planned.error.code === "rehost_preview_local_only") {
      return { ...refuse({ ...planned.error, message: `${agentId}'s terminal runs on its backend's host, and only Hmux there ` +
        "can restart it. Nothing was started." }), onThatHost: conversationAgentArgs({ conversationId, providerId, agentId, account }) };
    }
    return refuse(planned.error, running ? switchInstead
      : planned.error.code === "rehost_source_unobserved" ? ["show"] : undefined);
  }
  if (moves && continuation?.kind === "runtime_recover") {
    return refuse({ code: "conversation_chat_not_stopped", message: `${agentId} is a Chat Agent that was not stopped, so ` +
      "nothing was started. An account switch moves the same Agent once it is idle." }, switchInstead);
  }
  // Hmux proves a Host gone, or finishes a restart it already holds, only on
  // the Agent's own account.
  const restores = moves && Boolean(unrecorded || continuation?.sourceHost === "absent" || continuation?.retained);
  const details = moves ? { account: move.accountLabel ?? move.account, moves, restores } : { moves };
  if (!confirmRestart) return { ...base, ...details, ok: true, state: "preview", recovery: planned };
  let switching = { observation, onlyIfEnded: true };
  if (!moves || restores) {
    const recovery = await restart(collectManagedRehostNamed);
    Object.assign(details, { recovery });
    if (!recovery.ok || !moves) {
      return { ...base, ...details, ok: recovery.ok, state: recovery.state ?? "refused",
        execution: recovery.ok ? "completed" : !recovery.state || recovery.state === "refused" ? "refused"
          : "unconfirmed",
        ...(recovery.ok ? {} : { error: recovery.error }) };
    }
    const restored = await restart(collectManagedRehostPreview);
    if (!restored.observation) return { ...base, ...details, ok: false, state: "restored", error: restored.error };
    // Only the session this command itself just started may be stopped again,
    // once it is idle. Any other one runs for someone else.
    const own = recovery.receipt?.replayed === false && !recovery.continuation.retained &&
      boundSession(restored.observation) === recovery.receipt.replacementReceipt.sessionId;
    switching = { observation: restored.observation, ...(own
      ? { whenIdle: { timeoutMs: RESTORED_IDLE_MS, environment: {}, ...wait } } : { onlyIfEnded: true }) };
  }
  const accountSwitch = await switchTo({ ...switching, confirmRestart });
  return { ...base, ...details, ok: accountSwitch.ok, accountSwitch, execution: accountSwitch.execution,
    // A move that waits for the restored session to stop is not a refused one.
    state: !accountSwitch.ok && restores && accountSwitch.state !== "waiting" ? "restored" : accountSwitch.state,
    ...(accountSwitch.ok ? {} : { error: accountSwitch.error }) };
}

/** What the preview knows of the session that ends here. */
const sourceLine = ({ recovery }) => recovery.ok
  ? recoveryGuidance(recovery.continuation) ?? "Its session has ended."
  : "Only its backend can tell whether its session has ended. Apply refuses one that still runs.";

const NEXT_LABELS = { "switch-account": "Change its account", resume: "Continue it on its own account first", show: "Check it" };

export function formatConversationAgentResume(report) {
  const reference = { agentId: report.agentId, name: report.selector ?? report.agentId,
    selector: report.selector ?? report.agentId, backendId: report.backendProfileId };
  const { accountSwitch, recovery, next } = report;
  return withAgentId([
    `${report.providerId} conversation ${report.conversationId}: ${report.state}`,
    report.claimed
      ? `Agent: ${reference.name}. Nothing recorded which conversation it ran: this goes by your word that it was this one.`
      // Hmux refused its restart: another session wrote or holds the conversation now.
      : report.supersededBy || recovery?.writer || (recovery?.state === "refused" &&
          CONVERSATION_WRITER_REASONS.includes(/\((\w+)\)$/.exec(recovery.error?.targetFailure ?? "")?.[1]))
        ? `Agent: ${reference.name}`
        : `Agent: ${reference.name} has this conversation and keeps it`,
    ...(report.state === "preview" ? [
      sourceLine(report),
      `Apply gives the same Agent a new session on ${report.moves ? `account ${report.account}` : "its own account"}. ` +
        "Its manager, children, inbox, goal and name stay. Add --new-agent to start another Agent instead.",
      ...(report.restores ? ["It is restored on its own account first, and moves once it is idle."] : []),
      ...sharingLines(report),
      `Apply: ${dureCommandLine(report.continuation.apply.filter((word) => word !== "--json"))}`,
    ] : []),
    ...(report.state === "unchanged" ? ["It already runs as asked, so nothing was started."] : []),
    ...(report.state === "restored"
      ? [`It runs again on its own account. It did not move to account ${report.account}.`] : []),
    // The steps that ran say how they went and what continues exactly them.
    ...(accountSwitch ? [formatRunAccountSwitch(accountSwitch, reference)] : [
      ...(report.error ? [`${report.error.remoteCode ?? report.error.code}: ` +
        namedMessage(report.error.message ?? "Resume failed", reference)] : []),
      ...(report.error?.code === SHARING_NOT_AGREED ? [...sharingLines(report),
        `Apply and agree: ${dureCommandLine(report.continuation.apply.filter((word) => word !== "--json"))}`] : []),
      ...(report.state !== "preview" && recovery?.continuation ? formatRunRecovery(recovery, reference) : []),
      ...(report.restores && !report.ok
        ? [`It has not moved to account ${report.account}. Once it runs again: ` +
          runCommandLine(reference, "switch-account", "--account", report.account)] : []),
    ]),
    ...(report.onThatHost ? [`Run this on that host: ${dureCommandLine(report.onThatHost)}`] : []),
    ...(next ? [`${NEXT_LABELS[next[0]]}: ${runCommandLine(reference, ...next)}`] : []),
  ], report).join("\n");
}
