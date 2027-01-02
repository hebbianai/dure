// What `dure runs` says of a command it can't read: the one thing that is
// wrong and the forms of that action, where it used to print its whole help.
// It only names the problem. Whether a command is refused is decided where
// the command is read, so a mistake this table doesn't know still gets the
// forms and no false reason.

import { parseStopProcesses, validWorkIds } from "./account-switch-wait.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatCommandRows, rowsNamed } from "./command-help.mjs";
import { RUNS_COMMANDS } from "./runs-commands-help.mjs";
import { isPermissionOverride } from "./contracts/permission-resolution.mjs";

/** The actions of `dure runs` that take one agent, or none for `list`. */
export const RUNS_ACTIONS = Object.freeze(["list", "show", "open", "resume", "switch-account", "move", "notify", "recovery",
  "keep-awake", "follow-pr", "follow-checks", "lifecycle", "response", "rename", "handover", "compact"]);
/** The actions run-review.mjs reads, with the options each takes besides --backend and --json. */
const REVIEW_OPTIONS = Object.freeze({ review: ["reader"], answer: [] });
const EVERY_ACTION = Object.freeze([...RUNS_ACTIONS, ...Object.keys(REVIEW_OPTIONS), "parent", "queue", "scope"]);

/** How long --when-idle waits by default, and at most, in seconds. */
export const WHEN_IDLE_MAX_SECONDS = 86_400;
export const validWaitSeconds = (value) => /^[1-9][0-9]{0,4}$/.test(value) && Number(value) <= WHEN_IDLE_MAX_SECONDS;

/** What a person types to select one Agent, project or registered account:
 * a name or ID. */
export const SELECTOR = /^[^\u0000-\u001f\u007f]{1,512}$/u;
const NAMED = "is 1 to 512 characters and has no control character";

const RESUME = "To start an agent again with its conversation: dure runs resume AGENT previews, and --confirm-restart does it.";
const SHOW = "dure runs show AGENT says how an agent stands.";
const KEEP = "To end an agent's session and keep the agent: dure stop AGENT.";
const REMOVE = "To remove an agent for good: dure remove AGENT. To end only its session: dure stop AGENT.";
/** What somebody who typed a word `dure runs` doesn't have most likely wants. */
const ELSEWHERE = Object.freeze({
  restart: RESUME, start: RESUME, wake: RESUME,
  stop: KEEP, kill: KEEP, remove: REMOVE, delete: REMOVE,
  status: SHOW, get: SHOW, info: SHOW,
  read: "dure read AGENT shows an agent's terminal.", logs: "dure read AGENT shows an agent's terminal.",
  switch: "To change an agent's account: dure runs switch-account AGENT --account ACCOUNT. "
    + "Between Chat and terminal: dure runtime switch AGENT_ID chat|terminal.",
});

const PARENT_CHOICES = ["parent", "no-parent", "run-parent"];
/** Parent takes only its own options, and no other action takes them. */
export const PARENT_OPTIONS = new Set([...PARENT_CHOICES, "backend", "json"]);
/** Queue takes only its own options, and no other action takes --first. */
export const QUEUE_OPTIONS = new Set(["first", "backend", "json"]);
const CONVERSATION_ONLY = ["provider", "name", "idempotency-key", "worktree"];
const NOT_WITH_CONVERSATION = ["cwd", "space", "cursor", "move-plan", "when-idle", "without-background-work", "stop-processes",
  "timeout", "permission-override", "anyway", "redact", "first", ...PARENT_CHOICES];

const first = (checks) => {
  for (const check of checks) {
    const said = check();
    if (said) return said;
  }
  return undefined;
};

function formsOf(action) {
  return formatCommandRows(rowsNamed(RUNS_COMMANDS, action === "follow-checks" ? "follow-pr" : action));
}

/** What is wrong with `dure runs resume --conversation`. */
function conversationProblem(given, read, words) {
  const stray = NOT_WITH_CONVERSATION.find(given);
  return first([
    () => (words.length !== 1 || words[0] !== "resume")
      && "--conversation goes with dure runs resume and names no agent: dure runs resume --conversation ID --provider ID.",
    () => !given("provider") && "dure runs resume --conversation needs the provider that owns the conversation: --provider ID, as claude or codex.",
    () => !isDureDomainIdV1(read("provider")) && `--provider takes a provider's ID, as claude or codex, not "${read("provider")}".`,
    () => given("project") && given("path") && "Give --project or --path, not both.",
    () => given("worktree") && given("path") && "Give --worktree or --path, not both.",
    () => given("project") && !SELECTOR.test(read("project")) && `--project takes a project's name or ID, which ${NAMED}.`,
    () => ["path", "worktree"].some((option) => read(option) === "") && "--path and --worktree take a folder, not an empty word.",
    () => stray && `--${stray} doesn't go with dure runs resume --conversation.`,
    () => given("agent") && given("new-agent") && "Give --agent or --new-agent, not both.",
    () => given("share-conversations") && (given("new-agent") || !given("confirm-restart") || !given("account"))
      && "--share-conversations goes with --confirm-restart and --account, and not with --new-agent.",
    () => given("agent") && read("agent") !== "none" && given("idempotency-key")
      && "--idempotency-key goes with a new Agent: --new-agent or --agent none.",
    () => given("account") && !isDureDomainIdV1(read("account")) && "--account takes a registered account's ID here, or default. dure accounts list shows them.",
    () => given("agent") && !isDureDomainIdV1(read("agent")) && "--agent takes an Agent ID, or none.",
  ]);
}

/** What is wrong with `dure runs parent`. Another action's option is named
 * from the options as typed, which have no `rest`. */
function parentProblem(given, values, words) {
  const other = values.rest === undefined && Object.keys(values).find((option) => given(option) && !PARENT_OPTIONS.has(option));
  return first([
    () => other && `dure runs parent takes no --${other}: only --parent AGENT, --no-parent or --run-parent, with --backend and --json.`,
    () => words.length < 2 && "dure runs parent needs the agents to put somewhere else: their names or IDs.",
    () => PARENT_CHOICES.filter(given).length !== 1 && "dure runs parent needs one of --parent AGENT, --no-parent or --run-parent.",
  ]);
}

/** What is wrong with `dure runs queue`: an option of another action, named
 * from the options as typed, which have no `rest`. */
function queueProblem(given, values) {
  const other = values.rest === undefined && Object.keys(values).find((option) => given(option) && !QUEUE_OPTIONS.has(option));
  return other ? `dure runs queue takes no --${other}: only --first (with up), --backend and --json.` : undefined;
}

/** What is wrong with `dure runs scope` when another action's option precedes `scope`. */
function scopeProblem(given, values) {
  const other = values.rest === undefined && Object.keys(values).find((option) => given(option) && option !== "backend" && option !== "json");
  if (other === "expected-revision" || other === "idempotency-key") {
    return `Put --${other} after dure runs scope set.`;
  }
  return other ? `dure runs scope takes no --${other}.` : undefined;
}

/** What is wrong with `dure runs review` or `answer`: an option of another
 * action, named from the options as typed, which have no `rest`. */
function reviewProblem(given, values, action) {
  const taken = new Set([...REVIEW_OPTIONS[action], "backend", "json"]);
  const other = values.rest === undefined && Object.keys(values).find((option) => given(option) && !taken.has(option));
  const own = action === "review" ? "only --reader READER, with --backend and --json" : "only --backend and --json";
  return other ? `dure runs ${action} takes no --${other}: ${own}.` : undefined;
}

/** What is wrong with an action that takes one agent, or with `list`. */
function actionProblem(given, read, words, switchValues) {
  const [action, agent] = words;
  const choices = switchValues[action];
  const restarts = ["resume", "switch-account", "move"].includes(action);
  const onlyForConversation = CONVERSATION_ONLY.find(given);
  return first([
    () => PARENT_CHOICES.some(given) && "--parent, --no-parent and --run-parent go with dure runs parent.",
    () => given("first") && "--first goes with dure runs queue up.",
    () => given("reader") && "--reader goes with dure runs review.",
    () => given("anyway") && action !== "switch-account" && "--anyway goes with dure runs switch-account.",
    () => (given("agent") || given("new-agent")) && "--agent and --new-agent go with dure runs resume --conversation ID --provider ID.",
    () => onlyForConversation && `--${onlyForConversation} goes with dure runs resume --conversation ID --provider ID.`,
    () => action === "list" && words.length > 1 && "dure runs list takes no agent: dure runs show AGENT shows one.",
    () => action !== "list" && agent === undefined && `dure runs ${action} needs an agent: its name, project/name or ID.`,
    () => action !== "list" && !SELECTOR.test(agent) && `An agent's name or ID ${NAMED}.`,
    () => choices && words.length === 3 && !choices.includes(words[2])
      && `dure runs ${action} takes ${choices.slice(0, -1).join(", ")} or ${choices.at(-1)}, not "${words[2]}".`,
    () => choices && words.length > 3 && `dure runs ${action} takes one agent and one of ${choices.join(", ")}.`,
    () => action === "rename" && words.length < 3 && "dure runs rename needs the new name: dure runs rename AGENT NAME.",
    () => action === "rename" && words.length > 3 && 'dure runs rename takes the new name as one word: quote it, as "Phone messages".',
    () => action === "rename" && !words[2].trim() && "The new name is empty.",
    () => !choices && action !== "rename" && words.length > 2 && `dure runs ${action} takes one agent, not ${words.length - 1}.`,
    () => given("cursor") && action !== "list" && "--cursor goes with dure runs list.",
    () => given("redact") && action !== "show" && "--redact goes with dure runs show.",
    () => given("redact") && given("json") && "--redact produces redacted text and cannot be combined with --json.",
    () => given("cursor") && !isDureDomainIdV1(read("cursor")) && "--cursor takes the nextCursor that dure runs list --json printed.",
    () => action === "open" && !read("space") && "dure runs open needs the Space for the pane: --space ID|NAME. dure spaces list prints both.",
    () => action !== "open" && given("space") && "--space goes with dure runs open.",
    () => action === "move" && !given("project") && "dure runs move needs the project to move to: --project PROJECT.",
    () => action === "move" && !SELECTOR.test(read("project")) && `--project takes a project's name or ID, which ${NAMED}.`,
    () => action === "move" && (given("path") || given("cwd"))
      && "dure runs move takes a registered project, --project PROJECT, and no --path or --cwd.",
    () => action === "move" && given("confirm-restart") && !given("move-plan")
      && "--confirm-restart applies a plan: preview with dure runs move AGENT --project PROJECT, then run the Apply command it returns.",
    () => given("move-plan") && action !== "move" && "--move-plan goes with dure runs move.",
    () => given("move-plan") && !given("confirm-restart") && "--move-plan goes with --confirm-restart, as in the Apply command the preview returned.",
    () => action === "switch-account" && !SELECTOR.test(read("account") || "")
      && "dure runs switch-account needs the account: --account ACCOUNT|default. dure accounts list shows them.",
    () => action !== "switch-account" && given("account") && "--account goes with dure runs switch-account, and with resume --conversation.",
    () => given("confirm-restart") && !restarts && "--confirm-restart goes with resume, switch-account and move.",
    () => given("permission-override") && action !== "resume" && "--permission-override goes with dure runs resume.",
    () => given("permission-override") && !isPermissionOverride(read("permission-override"))
      && "--permission-override takes require_approvals, auto_edit or bypass_approvals.",
    () => given("when-idle") && (action !== "switch-account" || !given("confirm-restart"))
      && "--when-idle goes with dure runs switch-account AGENT --account ACCOUNT --confirm-restart.",
    () => given("share-conversations") && (!["resume", "switch-account"].includes(action) || !given("confirm-restart") || !given("account"))
      && "--share-conversations goes with --confirm-restart and --account, on switch-account or resume --conversation.",
    () => given("timeout") && !given("when-idle") && "--timeout goes with --when-idle.",
    () => given("timeout") && !validWaitSeconds(read("timeout")) && `--timeout takes 1 to ${WHEN_IDLE_MAX_SECONDS} seconds.`,
    () => given("without-background-work") && !given("when-idle") && "--without-background-work goes with --when-idle.",
    () => given("without-background-work") && !validWorkIds([read("without-background-work")].flat().join(",").split(","))
      && "--without-background-work takes the IDs the waiting switch named, separated by commas.",
    () => given("stop-processes") && !given("without-background-work") && "--stop-processes goes with --without-background-work.",
    () => given("stop-processes") && !parseStopProcesses(read("stop-processes"))
      && "--stop-processes takes PID:START pairs, as the waiting switch printed them.",
  ]);
}

/** What is wrong with the command a switch returns to stay on an account. */
function stayProblem(given, read, action) {
  if (!given("expected-operation-id") && !given("expected-revision")) return undefined;
  const revision = Number(read("expected-revision"));
  const AS_RETURNED = "--expected-operation-id and --expected-revision";
  return first([
    () => (action !== "switch-account" || given("conversation")) && `${AS_RETURNED} go with dure runs switch-account, as in the command a switch returned.`,
    () => given("confirm-restart") && `${AS_RETURNED} take no --confirm-restart: run the command as the switch returned it.`,
    () => (!given("expected-operation-id") || !given("expected-revision")) && `${AS_RETURNED} go together, as in the command a switch returned.`,
    () => (!isDureDomainIdV1(read("expected-operation-id")) || !Number.isSafeInteger(revision) || revision < 1)
      && `${AS_RETURNED} take the operation's ID and its revision, as in the command a switch returned.`,
  ]);
}

/** How the command's options name one that is typed with hyphens. */
const asRead = (name) => (name === "without-background-work" ? "withoutWork" : name.replace(/-([a-z])/g, (_, letter) => letter.toUpperCase()));

/** The message of a `dure runs` that can't be read. `values` are its options,
 * by the names they are typed with or as the command reads them; `words` the
 * rest and `switchValues` the words each action with
 * a value takes. */
export function runsUsage(values, words, switchValues = {}) {
  const read = (name) => values[name] ?? values[asRead(name)];
  const given = (name) => read(name) !== undefined && read(name) !== false;
  const [action] = words;
  const known = EVERY_ACTION.includes(action);
  const problem = first([
    () => action === undefined && `dure runs needs an action: ${EVERY_ACTION.join(", ")}.`,
    () => action === "scope" && (scopeProblem(given, values) ?? "This dure runs scope can't be read."),
    () => stayProblem(given, read, action),
    () => given("conversation") && (conversationProblem(given, read, words) ?? "This dure runs resume --conversation can't be read."),
    () => !known && `dure runs has no ${action}. ${Object.hasOwn(ELSEWHERE, action) ? ELSEWHERE[action] : `Its actions: ${EVERY_ACTION.join(", ")}.`}`,
    () => action === "parent" && (parentProblem(given, values, words) ?? "The agents or the parent of this dure runs parent can't be read."),
    () => action === "queue" && (queueProblem(given, values) ?? "This dure runs queue can't be read."),
    () => Object.hasOwn(REVIEW_OPTIONS, action) && (reviewProblem(given, values, action) ?? `This dure runs ${action} can't be read.`),
    () => actionProblem(given, read, words, switchValues),
  ]) ?? `This dure runs ${action} can't be read.`;
  const forms = known || given("conversation") ? formsOf(given("conversation") ? "resume" : action) : "";
  return [problem, ...(forms ? ["", forms] : []), "", RUNS_COMMANDS.footer].join("\n");
}
