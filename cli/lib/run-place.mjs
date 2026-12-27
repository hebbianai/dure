// `dure run --cloud-if-possible`, and a `dure run` without a place for a
// repository whose person chose the cloud when possible: the backend says whether the cloud can run the
// task, this file says so in one line, and the start that follows is an
// ordinary one with --cloud or without it (#4429).
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { startPlace } from "./agent-start-query.mjs";
import { cloudStep } from "./cloud-steps.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { hostName } from "./run-host-check.mjs";
import { CHOOSE_PLACE, CLOUD_CHOICE, chosenPlace } from "./contracts/start-place.mjs";
import { validSpawnParentClaim } from "./contracts/spawn-parent.mjs";
import { wholeProjectId } from "./project-selector.mjs";

export const CLOUDS = { codex: "Codex Cloud", claude: "Claude's cloud" };

/** Options whose work only a computer does. */
const COMPUTER_OPTIONS = [
  ["--worktree", (opts) => typeof opts.worktree === "string"],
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

function unpublished({ files, commits }) {
  const parts = [files > 0 && counted(files, "changed file", "changed files"), commits > 0 && counted(commits, "commit", "commits")]
    .filter(Boolean);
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

function refusal({ code, executionProfile }, cloud, backend) {
  const id = executionProfile?.reference_id;
  const account = id === undefined ? "its account" : `account “${id}”`;
  if (code === "cloud_usage_limit") return `${cloud} refused the task, because ${account} reached its limit.`;
  if (code === "cloud_rate_limit") return `${cloud} refused the task, because it is limiting ${account} for now.`;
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

/** The one line about everything Dure chose for this start. `notice` is the
 * start's own word about its account, which it can still change. */
export function placeLine(choice, { receipt, accountNotice: notice }, nowMs = Date.now()) {
  const { context, destination } = choice;
  if (destination.kind === "here") {
    const host = hostName(context.backend.profile);
    const why = whyHere(destination.why, context);
    // The account Dure took first is part of the sentence, not a second one.
    const account = notice?.reason === "first" ? ` It uses ${accountWords(receipt, notice, nowMs)}.` : "";
    return `Dure chose ${host}${why ? `: ${why}` : ", as when this Run was first sent."}${account}`;
  }
  const used = receipt.plan.request.executionProfile;
  const usage = notice?.reason === "first" ? notice
    : used.reference_id === choice.executionProfile.reference_id ? destination : {};
  return `Dure chose ${[CLOUDS[context.providerId], accountWords(receipt, usage, nowMs)].filter(Boolean).join(", ")}.${choice.setFor ? ` Set for ${choice.setFor}.` : ""}`;
}

function accountWords(receipt, { leftPercent, resetsAtMs }, nowMs) {
  const id = receipt.plan.request.executionProfile.reference_id;
  if (id === undefined) return "";
  const week = leftPercent === undefined ? ""
    : `: ${leftPercent}% left this week${resetsAtMs === undefined ? "" : `, resets in ${resetsIn(resetsAtMs, nowMs)}`}`;
  return `account “${id}”${week}`;
}

export const here = (why) => ({ kind: "here", why });

async function projectPlace(opts, { backend, requestBackend, projectPath }) {
  const project = await wholeProjectId(opts.project || undefined, { backend, requestBackend });
  if (project.error) throw Object.assign(new Error(project.error.message), project.error);
  return startPlace({ projectId: project.projectId, projectPath, implicitProject: !opts.projectSpecified && !opts.pathSpecified });
}

/** The repository whose person chose the cloud when possible for tasks of this
 * provider, or undefined. Asked at each start, so turning it off counts from
 * the next one. Without an answer the start is an ordinary one. */
async function chosenRepository(opts, context) {
  const { backend, providerId, requestBackend, deadlineMs } = context;
  if (opts.cloud || opts.here || opts.worktreeSpecified || !Object.hasOwn(CLOUDS, providerId) ||
      COMPUTER_OPTIONS.some(([, given]) => given(opts)) ||
      ![CLOUD_CHOICE, CHOOSE_PLACE].every((capability) => backend?.profile?.expected?.capabilities?.includes(capability))) return undefined;
  try {
    const { result } = await requestBackend(backend.profile, {
      operation: "agent_spawn.cloud_choice", requiredCapabilities: [CLOUD_CHOICE],
      body: { schemaVersion: 1, place: await projectPlace(opts, context) },
    }, { ...backend.transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }) });
    return result?.schemaVersion === 1 && Array.isArray(result.clouds) && result.clouds.includes(providerId) &&
      typeof result.repository === "string" ? result.repository : undefined;
  } catch {
    return undefined;
  }
}

/** Where Dure runs a task that names no place of its own; undefined for an
 * ordinary start, which says nothing of its place. */
export async function placeForRun(opts, context) {
  if (opts.cloudIfPossible) return chooseRunPlace(opts, context);
  const setFor = await chosenRepository(opts, { requestBackend: performBackendProfileRequest, ...context });
  return setFor && { ...await chooseRunPlace(opts, context), setFor };
}

/** Asks once, before anything starts, and turns `opts` into the start with
 * --cloud where the cloud can run it. */
export async function chooseRunPlace(opts, { requestBackend = performBackendProfileRequest, ...context }) {
  const { backend, providerId, executionProfile, idempotencyKey, projectPath, deadlineMs, parentClaim } = context;
  let ask;
  // The login the start takes: another one only where the backend found that this one can't run the task there.
  const choice = (destination) => ({ context, destination, executionProfile: destination.executionProfile ?? executionProfile, ask });
  const asked = COMPUTER_OPTIONS.filter(([, given]) => given(opts)).map(([name]) => name);
  if (asked.length > 0) return choice(here({ reason: "options", asked }));
  if (!Object.hasOwn(CLOUDS, providerId)) return choice(here({ reason: "provider" }));
  if (!backend?.profile?.expected?.capabilities?.includes(CHOOSE_PLACE)) return choice(here({ reason: "backend" }));
  const place = await projectPlace(opts, { backend, requestBackend, projectPath });
  const accountFixed = opts.account !== undefined || opts.noRecovery === true;
  // A check that fails is no reason not to start: the task runs here.
  ask = () => requestBackend(backend.profile, {
    operation: "agent_spawn.choose_place", requiredCapabilities: [CHOOSE_PLACE],
    body: { schemaVersion: 1, idempotencyKey, providerId, executionProfile, accountFixed,
      // A caller on another computer is no parent this backend can look up.
      ...(validSpawnParentClaim(parentClaim) ? { parentClaim } : {}),
      place },
  }, { ...backend.transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }) }).then(({ result }) => result, () => undefined);
  const result = await ask();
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
