import { randomUUID } from "node:crypto";
import { initialAgentName, requestAgentRename } from "./agent-name.mjs";
import { collectAgentSpawnQuery } from "./agent-spawn-query.mjs";
import { defaultAgentRunName, resolveAgentRunAccount } from "./agent-run.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { DURE_SLUG_RULE, isDureDomainIdV1, isDureProviderConversationRefV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { AGENT_NAME_CAPABILITY } from "./listed-agent-names.mjs";
import { appAdoptsBackgroundRuns, registerAgentRunInBackground, runReceiptSummary } from "./run-presentation.mjs";
import { runCommandLine, withAgentId } from "./run-reference.mjs";
import { shortId, shortIds } from "./short-id.mjs";

/** Help section for `dure runs resume --conversation`. */
export const RUNS_RESUME_CONVERSATION_HELP = `Resume --conversation continues an exact provider conversation in the Agent that has
it: the one the backend recorded, or whose session on this computer runs or last ran it.
When that Agent's session has ended, the same Agent gets a new session, on its own
account or the --account given, and keeps its manager, children, inbox, goal and name.
A session that still runs is refused and left running: to change its account, use
switch-account, and don't stop the Agent first. Several Agents on one conversation are
refused and listed, each with the command that continues it; --agent chooses one.
The preview says which Agent goes on; its Apply names that Agent with --agent (--agent
none when it found none) and is refused if it no longer has the conversation; run it
again after an uncertain response.
A new Agent is started when no Agent has the conversation, for example after the Agent
was removed, or with --new-agent. If an Agent in the same folder ended without anyone
recording its conversation, as in a reboot, it may be that one, so it is named and
nothing starts without --new-agent; --agent says that it is that one. A backend that
can't say which Agent has it starts a new one, and the preview and stderr say so.
--name accepts plain words in any language, as rename does.
--name, or a --project, --path or --worktree that isn't the Agent's own, needs
--new-agent while an Agent has the conversation. The new Agent's receipt then names the
dure stop AGENT --keep that ends the earlier one (continuation.stopEarlier in --json).
--provider names the provider that owns the conversation. For a new Agent --project or --path
selects the registered project; without either the current directory selects it.
It runs as a terminal session in the project's root folder, or with --worktree in
the project's existing Git worktree rooted at PATH, which also selects the project
unless --project is given. That folder must be the one the conversation started
in; dure runs resume AGENT_ID names it for a removed Agent. A Claude conversation
that started in a subfolder of the same checkout resumes in that subfolder while it
exists, and any other one in that root folder. --account selects the
account that owns the conversation, as for dure run. The preview records the plan
and returns an exact Apply command; --confirm-restart starts the Agent and prints
its Agent ID. A running local app lists it, as it does a dure run. A conversation
another session still holds is refused, and that session keeps running. Keep the
Apply command: it is also the retry after an uncertain response.`;

/** The Hmux create refusal for a conversation another managed session holds. */
const CONVERSATION_WRITER_CONFLICT = "hmux_managed_conversation_writer_conflict";
/** The Agent whose runtime switch holds the conversation, as Hmux's refusal
 * names it, and whether that switch still waits for its old session to stop. */
const SWITCH_HOLDER = /held for the runtime switch of (agent-[A-Za-z0-9_-]{1,128}), (which waits|whose old session \S+ has stopped)/;


/** Start a new Agent on an exact provider conversation that no Agent the
 * backend holds can resume. This composes the backend's existing Run creation
 * unchanged: the conversation reaches the provider's resume launch and the Hmux
 * create as its single-writer identity, so a conversation another live session
 * holds is refused there and that session is never stopped. The terminal
 * surface is pinned because only the Hmux create takes that reservation.
 * It runs in the project's root folder, or in the existing linked worktree
 * rooted at `worktreePath`; the backend starts a Claude conversation in the
 * subfolder of it that Claude recorded as its start, frozen at preview. Like a
 * `dure run`, the started Agent is registered with the local app, which then
 * lists it, and the app's record of an earlier Agent on the same conversation
 * points to it. `agentLookup` says why it is a new Agent: `none` has the
 * conversation, the caller asked for one (`not_asked`), or the backend cannot
 * say (`unsupported`); `notice` what could not be checked. `running` are the
 * sessions that run the conversation now; `heldBy` are the Agents that have the conversation: only this Run's own,
 * which an earlier try of the same request started, may be among them.
 * `mayHaveIt(folder)` finds the Agents whose conversation nobody knows: those
 * that worked `here` and don't run, and how many `others`.
 * `runsItNow(except)` looks once more, after a session that took the
 * conversation since refused the start, for the ID of the one Agent other than
 * `except` that runs it now, or undefined. `earlierAgents(except)` finds, once
 * the new Agent started, the IDs of those it took over from; `continuation.stopEarlier`
 * has the command that ends each and keeps it. Each Agent in `heldBy` and
 * `mayHaveIt` comes with the command that continues it, as `retry`. */
export async function collectRunConversationResume({
  conversationId, providerId, projectId, projectPath, worktreePath, agentName, account, idempotencyKey, previewWait,
  agentLookup = "none", notice, running = [], heldBy = [], mayHaveIt, runsItNow, earlierAgents, backendProfileId, confirmRestart, backend, resolveAppBackend, descriptor, requestBackend = performBackendProfileRequest,
  resolveAccount = resolveAgentRunAccount, register = registerAgentRunInBackground, environment, loadRegistry, callerBackend,
}) {
  const requestId = idempotencyKey ?? `resume-${randomUUID().replaceAll("-", "").slice(0, 12)}`;
  // The plan takes a handle. Bind a plain-text name to it too, so changing
  // --name under the same retry key still conflicts with the first plan.
  const name = agentName ?? defaultAgentRunName(`${providerId}-resume`, requestId);
  const needsDisplayName = !isDureSlugV1(name);
  const handle = needsDisplayName ? defaultAgentRunName(`${providerId}-resume`, JSON.stringify([requestId, name])) : name;
  const base = { providerId, conversationId, agentName: needsDisplayName ? initialAgentName(name) : name,
    agentLookup, execution: "not_requested",
    ...(notice ? { notice } : {}), ...(backendProfileId ? { backendProfileId } : {}) };
  const failure = (error, details = {}) => ({ ...base, ok: false, state: "unavailable", ...details, error });
  if (!isDureProviderConversationRefV1(conversationId) || !isDureDomainIdV1(requestId)) {
    return failure({ code: "runs_request_invalid", message: "The conversation ID or retry key is not a valid identifier." });
  }
  if (!base.agentName || /[\p{Cc}\u2028-\u202e\u2066-\u2069]/u.test(name)) {
    return failure({ code: "runs_request_invalid", message: "Use --name with a nonempty line of text without control characters." });
  }
  if (needsDisplayName && !backend.profile.expected?.capabilities?.includes(AGENT_NAME_CAPABILITY)) {
    return failure({ code: "agent_spawn_request_invalid",
      message: `This backend needs an ASCII handle for --name with ${DURE_SLUG_RULE}. Omit --name or update the backend.` });
  }
  let executionProfile;
  try {
    executionProfile = await resolveAccount({ descriptor, providerId, backendProfileId: backend.profile.id,
      account, backend, resolveAppBackend, requestBackend });
  } catch (error) {
    return failure({ code: error?.code ?? "agent_launch_account_unavailable", message: error?.message });
  }
  const spawn = (action, extra) => collectAgentSpawnQuery({ action, backend, requestBackend, ...extra });
  const preview = await spawn("preview", {
    previewWait, projectId, projectPath, providerId, agentName: handle,
    agentNameSupplied: agentName !== undefined,
    worktree: worktreePath === undefined ? { kind: "project_root" } : { kind: "existing_checkout_path", path: worktreePath },
    executionProfile, interactionPreference: "native_cli", providerConversationRef: conversationId,
    idempotencyKey: requestId, includePresentationProject: appAdoptsBackgroundRuns(descriptor, backend.profile),
    includeStartFolder: providerId === "claude",
  });
  if (preview.kind === "dure.agent_spawn.error" || !preview.receipt) {
    return failure(preview.error ?? { code: "agent_spawn_receipt_unavailable" });
  }
  const planned = preview.receipt;
  const refuse = (code, message, agents) => failure({ code, message },
    { state: "refused", execution: "refused", candidates: agents });
  const others = heldBy.filter(({ agentId }) => agentId !== planned.plan.agentId);
  if (others.length > 0) {
    return refuse("conversation_agent_changed", "Another Agent has this conversation, so no new one was started. " +
      "Continue it there, or add --new-agent.", others);
  }
  // Two sessions must not write one conversation. Its own, which an earlier
  // try started and could not record, is what this request finishes.
  const live = running.filter(({ sessionId }) => sessionId !== planned.plan.launch?.sessionId);
  if (live.length > 0 && planned.state !== "succeeded") {
    return refuse("conversation_session_running", "Another session here still runs this conversation " +
      `(${live.map(({ sessionId }) => sessionId).join(", ")}), so no new Agent was started. See dure ls, or run this again ` +
      "after it exits.", []);
  }
  const backendId = backend.profile.id;
  // The Apply names the resolved project and account, so a retry cannot
  // follow a changed directory or app account selection to another plan.
  const resolvedProject = planned.plan.request.projectId;
  const resolvedAccount = executionProfile.kind === "credential_reference" ? executionProfile.reference_id : "default";
  const plannedWorktree = planned.plan.request.worktree;
  const resolvedWorktree = plannedWorktree.kind === "existing_checkout" ? plannedWorktree.instance.canonicalPath : null;
  // A replayed start needs no second answer: it already runs.
  const unrecorded = mayHaveIt && planned.state !== "succeeded" ? await mayHaveIt({ projectId: resolvedProject,
    ...(resolvedWorktree === null ? {} : { worktreePath: resolvedWorktree }) }) : undefined;
  if (unrecorded?.here.length > 0) {
    return refuse("conversation_agent_unrecorded", (unrecorded.here.length === 1 ? "This Agent" : "One of these Agents") +
      " may have this conversation: it worked in this folder, and nothing recorded which conversation it ran. No new Agent " +
      "was started. Continue it only if you know that it ran this one; otherwise add --new-agent." +
      (unrecorded.others ? ` ${notChecked(unrecorded.others, providerId)}` : ""), unrecorded.here);
  }
  const prepared = {
    ...base, ok: true, state: "preview", agentId: planned.plan.agentId, operationId: planned.operationId,
    projectId: resolvedProject, worktreePath: resolvedWorktree, account: resolvedAccount,
    ...(preview.startFolder ? { startFolder: preview.startFolder } : {}),
    ...(unrecorded?.others ? { notChecked: unrecorded.others } : {}),
    continuation: {
      requestId,
      apply: ["runs", "resume", "--conversation", conversationId, "--provider", providerId,
        // The Apply starts another Agent only as this preview said.
        ...({ none: ["--agent", "none"], not_asked: ["--new-agent"] }[agentLookup] ?? []),
        "--project", resolvedProject, ...(resolvedWorktree === null ? [] : ["--worktree", resolvedWorktree]),
        // A made-up name is derived from the retry key again, so only a
        // given one is passed on, and the retry records the same fact.
        ...(agentName === undefined ? [] : name.startsWith("-") ? [`--name=${name}`] : ["--name", name]), "--account", resolvedAccount,
        "--idempotency-key", requestId, "--confirm-restart", "--backend", backendId, "--json"],
      status: ["spawn", "status", "--operation-id", planned.operationId, "--backend", backendId, "--json"],
    },
  };
  if (!confirmRestart) return prepared;
  const finished = planned.recovery.kind === "none";
  if (needsDisplayName && !finished) {
    const kept = await requestAgentRename({ backend, requestBackend, agentId: planned.plan.agentId,
      name, called: handle, initial: true, environment, loadRegistry, callerBackend });
    if (kept.error) return failure({ ...kept.error,
      message: "The backend could not keep --name before launch. Update the backend or preview again without --name and its retry key." });
    prepared.agentName = kept.name ?? base.agentName;
  }
  // A replayed key returns its durable plan; a lost successful response is
  // reported from that receipt instead of launching again.
  const report = finished ? preview : await spawn("apply", {
    operationId: planned.operationId, planToken: planned.plan.planToken,
    expectedLastSequence: planned.lastSequence,
  });
  if (report.kind === "dure.agent_spawn.error" || !report.receipt) {
    return { ...prepared, ok: false, state: "unconfirmed", execution: "unconfirmed",
      error: report.error ?? { code: "agent_spawn_receipt_unavailable" } };
  }
  const receipt = report.receipt;
  const summary = runReceiptSummary(report);
  if (receipt.state === "succeeded") {
    // A replayed plan registers too: the app keeps one record of a Run.
    const registration = await register({ report: { kind: "dure.agent_spawn.apply", receipt },
      profile: backend.profile, projectPath: preview.presentationProject?.root, descriptor });
    // The new Agent runs, whatever this look finds. After a repeat of an Apply
    // that had succeeded, whoever has the conversation may have come later.
    const earlier = planned.state === "succeeded" ? []
      : await earlierAgents?.(planned.plan.agentId).catch(() => undefined) ?? [];
    return { ...prepared, state: "completed", execution: "completed", sessionId: summary.sessionId, receipt,
      ...(earlier.length === 0 ? {} : { continuation: { ...prepared.continuation,
        stopEarlier: earlier.map((agentId) => ["stop", agentId, "--keep", "--backend", backendId]) } }),
      ...(registration ? { registration } : {}) };
  }
  const code = receipt.terminalCode ?? receipt.recovery?.error_code ?? "agent_spawn_incomplete";
  if (code === CONVERSATION_WRITER_CONFLICT) {
    const refused = { ...prepared, ok: false, state: "refused", execution: "refused", receipt };
    const [, holder, waits] = SWITCH_HOLDER.exec(receipt.recovery?.error_detail ?? "") ?? [];
    if (holder) {
      return { ...refused, error: { code, message: `Agent ${holder} is moving this conversation to a new session` +
        (waits === "which waits" ? " and waits for its old session to stop" : ", which starts next") +
        `, so nothing started. Once its switch has finished (dure runtime get ${holder}), continue the ` +
        "conversation with that Agent." } };
    }
    // Anything the look can't establish names nobody.
    const now = await runsItNow?.(planned.plan.agentId).catch(() => undefined);
    // It runs, so it is opened, not resumed.
    if (now) {
      return { ...refused, runningAgentId: now, error: { code, message: `Agent ${now} runs this conversation now, ` +
        "so nothing started and its session was left running. Open that Agent, below, to continue the conversation " +
        "there, or run this Apply again after it exits." } };
    }
    return { ...refused, error: { code, message: "Another session still holds this conversation, so nothing started " +
      "and that session was left running. Continue it with its own Agent (dure ls), or run this Apply again after it " +
      "exits." } };
  }
  return { ...prepared, ok: false, state: "unconfirmed", execution: receipt.state, receipt,
    error: { code, message: `The new Agent's launch is ${receipt.state}. Inspect status before retrying this Apply.` } };
}

/** What a new Agent on a conversation can't rule out, or undefined: the
 * backend is older than the lookup, or Hmux here didn't answer. */
export function newAgentNotice({ agentLookup, hmuxAnswered }) {
  if (agentLookup === "unsupported") return "This backend can't say whether an Agent has this conversation. To keep one " +
    "that does, with its manager, children and inbox, use dure runs switch-account AGENT --account ACCOUNT instead.";
  if (hmuxAnswered) return undefined;
  return agentLookup === "not_asked"
    ? "Hmux on this computer didn't say which sessions run this conversation, so one may still run it."
    : "Hmux on this computer didn't say which sessions run this conversation, so only the Agents whose conversation " +
      "the backend recorded were checked.";
}

const notChecked = (count, providerId) => `Not checked: ${count} other ${providerId} Agent${count === 1 ? "" : "s"} ` +
  "whose conversation nothing recorded.";

export function formatRunConversationResume(report) {
  const head = `${report.providerId} conversation ${report.conversationId}: ${report.state}`;
  const show = shortIds([report.sessionId, report.agentId].filter((id) => id !== undefined));
  return withAgentId([
    head,
    ...(report.agentId ? [`Agent: ${report.agentName} in project ${shortId(report.projectId)}` +
      (report.worktreePath ? `, worktree ${report.worktreePath}` : "")] : []),
    ...(report.state === "preview" ? [
      ...(report.notice ? [report.notice] : []),
      `Apply starts a new terminal Agent on this conversation in ${report.startFolder
        ? report.startFolder
        : report.worktreePath
          ? `the worktree ${report.worktreePath}` : "the project's root folder"}, with account ` +
        `${report.account}. It refuses a conversation another session still holds and never stops that session.`,
    ] : []),
    ...(report.sessionId ? [`Session: ${show(report.sessionId)}`,
      `Open: ${dureCommandLine(["runs", "open", show(report.agentId)])} --space <space-id>`] : []),
    ...(report.continuation?.stopEarlier ?? []).map((command) => `Next: ${command[1]} still has this conversation and is ` +
      `not ended. To end it and keep it for reading: ${dureCommandLine(command)}`),
    ...(report.registration?.state === "failed"
      ? [`Registration: failed (${report.registration.error.code}); the app lists this Agent once it is opened.`] : []),
    ...(report.error ? [`${report.error.remoteCode ?? report.error.code}: ${report.error.message ?? "Resume failed"}`] : []),
    ...(report.candidates ?? []).map(({ retry }) =>
      `  ${dureCommandLine([...retry, ...(report.backendProfileId ? ["--backend", report.backendProfileId] : [])])}`),
    ...(report.runningAgentId ? [`Open: ${runCommandLine({ selector: report.runningAgentId,
      backendId: report.backendProfileId }, "open")} --space <space-id>`] : []),
    ...(report.notChecked ? [notChecked(report.notChecked, report.providerId)] : []),
    ...(report.continuation && report.state !== "completed" ? [
      `${report.state === "preview" ? "Apply" : "Retry"}: ${dureCommandLine(report.continuation.apply)}`,
      `Status: ${dureCommandLine(report.continuation.status)}`,
    ] : []),
    // A Session means its Run record is there, which selects it by its short ID.
  ], { agentId: report.agentId, ...(report.sessionId ? { show } : {}) }).join("\n");
}
