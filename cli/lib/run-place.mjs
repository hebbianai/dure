// `dure run --cloud-if-possible`, and a `dure run` without a place for a
// repository whose person chose the cloud when possible: the backend says
// whether the cloud can run the task, this file says so in one line, and the
// start that follows is an ordinary one with --cloud or without it (#4429).
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { startPlace } from "./agent-start-query.mjs";
import { cloudStartRefused, cloudStep, taskLimit } from "./cloud-steps.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { hostName } from "./run-host-check.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { CHOOSE_PLACE, CLOUD_CHOICE, PRIVATE_TASK, chosenPlace, privateFinding } from "./contracts/start-place.mjs";
import { validSpawnParentClaim } from "./contracts/spawn-parent.mjs";
import { wholeProjectId } from "./project-selector.mjs";

export const CLOUDS = { codex: "Codex Cloud", claude: "Claude's cloud" };

/** Options whose work only a computer does. */
const COMPUTER_OPTIONS = [
  ["--base-commit", (opts) => opts.baseCommit !== undefined],
  ["--branch", (opts) => opts.branch !== undefined],
  ["--setup-command", (opts) => opts.setupCommand !== undefined],
  ["--runtime terminal", (opts) => opts.runtime === "terminal"],
  ["--send-delivery", (opts) => opts.sendDelivery !== undefined],
  ["--permission-override", (opts) => opts.permissionOverride !== undefined],
  ["--skip-permissions", (opts) => opts.skipPermissions === true],
  ["--model", (opts) => opts.model !== undefined],
  ["--effort", (opts) => opts.effort !== undefined],
  // A lead starts and merges with this computer's Dure.
  ["--lead", (opts) => opts.lead === true],
];

const counted = (count, one, many) => `${count} ${count === 1 ? one : many}`;

const unseen = ({ files, commits }) =>
  [files > 0 && counted(files, "changed file", "changed files"), commits > 0 && counted(commits, "commit", "commits")].filter(Boolean);

function unpublished({ files, commits }) {
  const parts = unseen({ files, commits });
  const several = parts.length > 1 || files + commits > 1;
  return `${parts.join(" and ")} ${several ? "aren't" : "isn't"} pushed, so the cloud wouldn't see ${several ? "them" : "it"}.`;
}

const SETUP = {
  cloud_claude_checkout: "Claude's cloud needs a clean checkout of GitHub's main branch, with only published commits on its other branches and tags.",
  cloud_cli_missing: "Codex Cloud needs Codex CLI on the backend's computer. Install version 0.179.0 or later.",
  cloud_cli_old: "Codex CLI on the backend's computer is too old for Codex Cloud. Update it to 0.179.0 or later.",
  cloud_claude_missing: "Claude's cloud needs Claude Code on the backend's computer. Install it.",
  cloud_claude_old: "Claude Code on the backend's computer is too old for Claude's cloud. Update it.",
  cloud_runtime_unsupported: "its backend can't start cloud agents of this provider.",
  cloud_claude_trust: "Claude doesn't trust this folder yet. Once a local Claude agent has asked about it, later tasks can use the cloud.",
};

function whyHere(why, { providerId, executionProfile, backend }) {
  const cloud = CLOUDS[providerId];
  switch (why.reason) {
    case "cloud_task_private": return privateFinding(why) && `${privateFinding(why)}.`;
    case "provider": return `Dure can't start ${providerId} agents in the cloud.`;
    case "repository": return "the project isn't a repository on GitHub, where the cloud takes it from.";
    case "unreadable": return "Dure couldn't tell in time what the cloud would see of this project.";
    case "unchecked": return "Dure couldn't check whether the cloud can run it.";
    case "default_branch": return "Git doesn't know which branch the cloud starts from. For the next time, run git remote set-head origin --auto.";
    case "unpublished": return unpublished(why);
    case "branch": return `the cloud starts from ${why.name}, which ${[
      why.ahead > 0 && `doesn't have ${counted(why.ahead, "commit", "commits")} of this checkout`,
      why.behind > 0 && `has ${counted(why.behind, "commit", "commits")} that this checkout doesn't have`,
    ].filter(Boolean).join(" and ")}.`;
    case "account": return `account “${why.id}” ran this project in the cloud before, but Dure can't choose it by itself. To use it there: ` +
      dureCommandLine(["run", "--cloud", "--account", why.id]);
    case "room": return `no ${providerId === "codex" ? "Codex" : "Claude"} account that can run this project in the cloud has room.`;
    case "project_accounts": return "this project's allowed account set doesn't allow a cloud account for this task.";
    case "unmeasured": return `Dure can't tell how much of its plan ${account(executionProfile)} has left, and a task you don't send to the cloud yourself never uses paid usage.`;
    case "not_chosen": return "its repository doesn't use the cloud by itself any more.";
    case "unused": return `${cloud} isn't set up for this project and account yet, as far as Dure knows. Start one task there with ` +
      "dure run --cloud. When that works, later ones can go there by themselves.";
    case "setup": return SETUP[why.code] ??
      [`${cloud} isn't set up for this project yet.`, cloudStep(why.code, executionProfile, backend?.profile?.id) ??
        `The check ended with ${why.code}.`].join("\n");
    case "refused": return refusal(why, cloud, backend);
    case "options": return `the cloud can't do what ${why.asked.join(", ")} ${why.asked.length > 1 ? "ask" : "asks"} for.`;
    case "backend": return "its backend can't say yet whether the cloud can run this task. Update the backend.";
    default: return undefined;
  }
}

const account = (executionProfile) => executionProfile?.reference_id === undefined ? "its account" : `account “${executionProfile.reference_id}”`;

export function refusal({ code, executionProfile, alternative, detail }, cloud, backend) {
  if (code === "cloud_start_refused") return cloudStartRefused(detail);
  if (code === "cloud_task_limit") return taskLimit(alternative);
  if (code === "cloud_usage_limit") return `${cloud} refused the task, because ${account(executionProfile)} reached its limit.`;
  if (code === "cloud_rate_limit") return `${cloud} refused the task, because it is limiting ${account(executionProfile)} for now.`;
  const step = cloudStep(code, executionProfile, backend?.profile?.id);
  return SETUP[code] ?? (step ? `${cloud} isn't set up for this project yet.\n${step}` : `${cloud} refused the task.`);
}

function resetsIn(resetsAtMs, nowMs) {
  const minutes = Math.max(1, Math.round((resetsAtMs - nowMs) / 60_000));
  if (minutes < 60) return counted(minutes, "minute", "minutes");
  const hours = Math.round(minutes / 60);
  return hours < 48 ? counted(hours, "hour", "hours") : counted(Math.round(hours / 24), "day", "days");
}

/** Whether the place line already says what `notice` would say. */
export const placeSaysAccount = ({ destination }, notice) =>
  notice.reason === "first" || (notice.reason === "planned" && destination.kind === "cloud");

const COMMIT = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;

/** The commit Dure's own worktree for a start here begins at, where that isn't
 * the project folder's: what keeps the task here is in the folder it was asked from. */
export function worktreeBase(choice) {
  const base = choice?.destination.why?.baseCommitSha;
  return COMMIT.test(base) ? base : undefined;
}

export function worktreeLine(receipt, why) {
  const { worktree } = receipt.plan.request;
  if (worktree?.kind !== "dedicated") return "";
  const files = why?.reason === "unpublished" ? why.files : 0;
  const beside = why?.baseCommitSha !== undefined;
  const from = beside && why.reason === "unpublished" && why.baseCommitSha === worktree.base_commit_sha ? " from your folder's commit" : "";
  return ` It works in its own worktree${from}, branch ${worktree.branch}.` +
    (files > 0 ? " It doesn't have your changed files." : "") +
    // --here is the project folder, which doesn't have another folder's files.
    (files > 0 && !beside ? " To work with them, use --here." : "");
}

function unsentLine(unsent) {
  const parts = unseen(unsent ?? {});
  return parts.length > 0 ? ` It doesn't get ${parts.join(" and ")} from your folder.` : "";
}

/** The one line about everything Dure chose for this start. `notice` is the
 * start's own word about its account, which it can still change. */
export function placeLine(choice, { receipt, accountNotice: notice }, nowMs = Date.now()) {
  const { context, destination } = choice;
  if (destination.kind === "here") {
    const host = hostName(context.backend.profile);
    const [why, ...steps] = whyHere(destination.why, context)?.split("\n") ?? [];
    const worktree = worktreeLine(receipt, destination.why);
    const period = worktree && why && !/[.!?]$/.test(why) ? "." : "";
    // The account Dure took first is part of the sentence, not a second one.
    const uses = notice?.reason === "first" ? ` It uses ${accountWords(receipt, notice, nowMs)}.` : "";
    const reason = why ? `: ${why}${period}` : ", as when this Run was first sent.";
    return [`Dure chose ${host}${reason}${worktree}${uses}`, ...steps].join("\n");
  }
  const used = receipt.plan.request.executionProfile;
  const usage = notice?.reason === "first" ? notice
    : used.reference_id === choice.executionProfile.reference_id ? destination : {};
  return `Dure chose ${[CLOUDS[context.providerId], accountWords(receipt, usage, nowMs)].filter(Boolean).join(", ")}.${destination.setFor ? ` Set for ${destination.setFor}.` : ""}${unsentLine(destination.unsent)}`;
}

function accountWords(receipt, { leftPercent, resetsAtMs }, nowMs) {
  const id = receipt.plan.request.executionProfile.reference_id;
  if (id === undefined) return "";
  const week = leftPercent === undefined ? ""
    : `: ${leftPercent}% left this week${resetsAtMs === undefined ? "" : `, resets in ${resetsIn(resetsAtMs, nowMs)}`}`;
  return `account “${id}”${week}`;
}

export const here = (why) => ({ kind: "here", why });

/** Where Dure runs a task that names no place of its own; undefined for an
 * ordinary start, which says nothing of its place. The backend reads at each
 * start whether the person chose the cloud for the repository. */
export async function placeForRun(opts, context) {
  if (opts.cloudIfPossible) return chooseRunPlace(opts, context);
  const { backend, providerId } = context;
  if (opts.cloud || opts.here || opts.worktreeSpecified || !Object.hasOwn(CLOUDS, providerId) ||
      COMPUTER_OPTIONS.some(([, given]) => given(opts)) ||
      ![CLOUD_CHOICE, CHOOSE_PLACE].every((capability) => backend?.profile?.expected?.capabilities?.includes(capability))) return undefined;
  // Without an answer the start is an ordinary one, with its own errors.
  const choice = await chooseRunPlace(opts, { ...context, onlyIfChosen: true }).catch(() => undefined);
  return ["not_chosen", "unchecked", "backend"].includes(choice?.destination.why?.reason) ? undefined : choice;
}

export function askPlace({ backend, requestBackend = performBackendProfileRequest, deadlineMs, onlyIfChosen, parentClaim },
  { idempotencyKey, providerId, executionProfile, accountFixed, place, note }) {
  const check = note !== undefined && backend.profile.expected.capabilities.includes(PRIVATE_TASK);
  return requestBackend(backend.profile, {
    operation: "agent_spawn.choose_place", requiredCapabilities: [CHOOSE_PLACE, ...(check ? [PRIVATE_TASK] : []), ...(onlyIfChosen ? [CLOUD_CHOICE] : [])],
    body: { schemaVersion: 1, idempotencyKey, providerId, executionProfile, accountFixed,
      // A caller on another computer is no parent this backend can look up.
      ...(validSpawnParentClaim(parentClaim) ? { parentClaim } : {}),
      ...(check ? { note } : {}),
      ...(onlyIfChosen ? { onlyIfChosen } : {}),
      place },
  }, { ...backend.transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }) }).then(({ result }) => result, (error) => {
    const refusal = backendRequestFailure(error, backend.profile);
    return refusal.remoteCode === "cloud_task_private" ? { refusal } : undefined;
  });
}

/** Asks once, before anything starts, and turns `opts` into the start with
 * --cloud where the cloud can run it. */
export async function chooseRunPlace(opts, { requestBackend = performBackendProfileRequest, note, ...context }) {
  const { backend, providerId, executionProfile, idempotencyKey, projectPath, deadlineMs, parentClaim, onlyIfChosen } = context;
  let ask;
  // The login the start takes: another one only where the backend found that this one can't run the task there.
  const choice = (destination) => ({ context, destination, executionProfile: destination.executionProfile ?? executionProfile, ask });
  const asked = COMPUTER_OPTIONS.filter(([, given]) => given(opts)).map(([name]) => name);
  if (asked.length > 0) return choice(here({ reason: "options", asked }));
  if (!Object.hasOwn(CLOUDS, providerId)) return choice(here({ reason: "provider" }));
  if (!backend?.profile?.expected?.capabilities?.includes(CHOOSE_PLACE)) return choice(here({ reason: "backend" }));
  const project = await wholeProjectId(opts.project || undefined, { backend, requestBackend });
  if (project.error) throw Object.assign(new Error(project.error.message), project.error);
  const place = startPlace({ projectId: project.projectId, projectPath, implicitProject: !opts.projectSpecified && !opts.pathSpecified });
  const accountFixed = opts.account !== undefined || opts.noRecovery === true;
  // A check that fails is no reason not to start: the task runs here.
  ask = (key = idempotencyKey, text) => askPlace({ backend, requestBackend, deadlineMs, onlyIfChosen, parentClaim },
    { idempotencyKey: key, providerId, executionProfile, accountFixed, place, note: text });
  const result = await ask(idempotencyKey, note);
  if (result?.refusal) {
    opts.cloud = true;
    return { ...choice({ kind: "cloud" }), refusal: result.refusal };
  }
  if (result === undefined) return choice(here({ reason: "unchecked" }));
  const destination = chosenPlace(result);
  if (!destination) return choice(here({ reason: "backend" }));
  if (destination.kind === "cloud") {
    opts.cloud = true;
    // Without a saved environment the start would look for the last one.
    if (providerId === "codex") opts.environmentId = destination.environmentId ?? "default";
  }
  return choice(destination);
}
