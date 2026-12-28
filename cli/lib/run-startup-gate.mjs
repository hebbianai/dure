// First-run prompts a provider stops at before it reads anything, including a
// prompt handed to its launch command: the folder-trust prompt of Claude and
// Antigravity, Codex's sign-in screen and its question about hooks that are new
// or changed, and Claude's one-time question whether to turn on Code Mode.
import { ownLoginWords, resumeLoginFailure } from "./contracts/agent-login-failures.mjs";
import { firstSetupLogin } from "./contracts/account-preparation-check.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";

const FIRST_SETUP_OPEN = "antigravity_first_setup_open";
const STARTUP_GATES = ["workspace_trust", "login", "code_mode", "hook_review"];

/** The gate a prompt delivery that stopped at one names. */
const PROMPT_DELIVERY_GATES = {
  agent_spawn_prompt_behind_code_mode: "code_mode",
  agent_spawn_prompt_behind_hook_review: "hook_review",
  agent_spawn_prompt_behind_login: "login",
  agent_spawn_prompt_behind_workspace_trust: "workspace_trust",
};

/** What the agent shows a person at each gate, and at the two waits that name
 * none. Only a person answers it. */
const GATE_QUESTIONS = {
  workspace_trust: "Dure didn't ask the person about this folder, so the agent asks in its own terminal, and only they decide that.",
  login: "The agent's account is not signed in, and only a person signs it in.",
  code_mode: "The agent is asking once whether to turn on Code Mode, and only a person decides that.",
  hook_review: "The agent is asking about hooks that are new or changed, and only a person decides that.",
  approval: "The agent is asking for an approval.",
  terminal: "Something in the agent's terminal needs a person.",
};

/** What a receipt that stopped at the start can say of its agent: it tells how
 * the start went, and the agent may have gone on or ended since. */
const STARTED_NOT_WORKING = "The agent was started, but was not working yet.";
const PROMPT_HELD = "agent_spawn_prompt_held";

/** Whether the Host holds the Run's prompt for a reason the receipt doesn't name. */
export const holdsPrompt = (receipt) => receipt?.state !== "succeeded" && receipt?.recovery?.error_code === PROMPT_HELD;

/** The evidence of the Run's runtime launch. */
export const launchEvidence = (receipt) => Array.isArray(receipt?.completed)
  ? receipt.completed.find((stage) => stage?.stage === "runtime_launch")?.evidence : undefined;

/** The gate a prompt delivery's failure code names, or null. */
const gateNamedBy = (code) => (Object.hasOwn(PROMPT_DELIVERY_GATES, code ?? "") ? PROMPT_DELIVERY_GATES[code] : null);

/**
 * The first-run gate a Run that has not succeeded is stopped at: `login` (the
 * account's login is missing or expired, so Codex shows its sign-in screen or
 * Claude fails its first turn at sign-in), `workspace_trust` (the provider's
 * folder-trust prompt), `code_mode` (Claude's one-time Code Mode question) or
 * `hook_review` (Codex's question about hooks that are new or changed).
 * Its runtime launch records a gate it saw before the
 * prompt; a gate the provider met only after taking a typed prompt, as Claude
 * meets its sign-in, and any gate released readers don't know, as Codex's
 * question about its hooks, is named by the prompt delivery it stopped. Null for a
 * succeeded Run, whose gate was answered, and for a receipt that recorded no
 * known gate.
 */
export function stoppedAtStartupGate(receipt) {
  return receipt?.state === "succeeded" ? null : recordedStartupGate(receipt);
}

/** The first-run gate a start's Host named after its receipt (`startWait` of
 * start-wait.mjs), or null for a wait that names none. */
export const watchedStartupGate = (startWait) => (STARTUP_GATES.includes(startWait?.on) ? startWait.on : null);

/** The first-run gate a Run's receipt names, answered since or not: a Run
 * without a prompt succeeds while its provider still stands at one. */
export function recordedStartupGate(receipt) {
  if (!Array.isArray(receipt?.completed)) return null;
  const kind = launchEvidence(receipt)?.startup_gate?.kind ?? gateNamedBy(receipt.recovery?.error_code);
  return STARTUP_GATES.includes(kind) ? kind : null;
}

/** The command that opens an Agent's pane in the app, in `spaceId` or a Space
 * the reader chooses. It answers nothing the Agent asks. */
export function openInApp({ agentId, backendProfileId, spaceId = "SPACE" }) {
  const backend = backendProfileId ? ["--backend", backendProfileId] : [];
  return `${dureCommandLine(["runs", "open", agentId, "--space", spaceId, ...backend])} in the app`;
}

/** The same, or in a terminal of their own where its Session is known. */
function waitingTerminalCommands({ agentId, sessionId, workspaceId, backendProfileId }) {
  const backend = backendProfileId ? ["--backend", backendProfileId] : [];
  return [
    ...(sessionId && workspaceId
      ? [`${dureCommandLine(["attach", sessionId, "--workspace", workspaceId, ...backend])} in a terminal`] : []),
    openInApp({ agentId, backendProfileId }),
  ].join(", or ");
}

/** What becomes of the task once the person is past the gate. The same gate
 * recorded by the launch stood before the prompt went in, so the launch
 * command or the Host holds the task behind it; for a gate only the delivery
 * names, the backend's detail says. Null for a Run that does neither. */
function taskPastGate(receipt, gate) {
  if (receipt.recovery?.kind === "retry_required") {
    return "Nothing was typed into it: once they're past it, run the same command again with " +
      `--idempotency-key ${receipt.plan.request.idempotencyKey}, which sends the task.`;
  }
  if (receipt.recovery?.kind !== "do_not_replay_prompt") return null;
  return launchEvidence(receipt)?.startup_gate?.kind === gate
    ? "Once they're past it, the agent starts on the task by itself: do not send the task again."
    : "The detail says what becomes of the task once they're past it.";
}

/** What `dure run` says about a Run whose prompt delivery stopped at a
 * first-run gate: that its agent was started, that only a person answers the
 * gate, how to show them the agent's waiting terminal, unless its pane is open
 * in the app, and what becomes of the task then. A watched start already
 * names the waiting terminal. Null for any other Run. */
export function startupGateGuidance({ receipt, source, startWait }, presentation = null) {
  if (receipt?.state === "prompt_delivery_uncertain" && receipt.recovery?.error_code === FIRST_SETUP_OPEN) {
    const { agentId, request } = receipt.plan;
    const session = launchEvidence(receipt)?.session;
    const show = waitingTerminalCommands({ agentId, sessionId: session?.sessionId, workspaceId: session?.workspaceId,
      backendProfileId: source?.profileId });
    const login = firstSetupLogin({ detail: receipt.recovery.error_detail }) ?? request.executionProfile?.reference_id ?? "the default account";
    return "Antigravity's first setup is still open for " + login + "." +
      " Answer its questions in the agent's terminal (" + show + ") and do not send the task again.";
  }
  if (holdsPrompt(receipt)) {
    const held = "Dure holds the task and types it once the agent takes one: do not send the task again.";
    const setup = receipt.plan.request.providerId === "claude" && (!startWait || startWait.on === "terminal")
      ? "Even after folder trust, a new account may still ask you to choose a theme and review the security notes. " : "";
    if (startWait) return setup + held;
    const session = launchEvidence(receipt)?.session;
    const where = presentation?.state === "opened" ? "Its pane is open in the app."
      : `Check its terminal with ${waitingTerminalCommands({ agentId: receipt.plan.agentId, ...session, backendProfileId: source?.profileId })}.`;
    return `${STARTED_NOT_WORKING} ${setup}${where} ${held}`;
  }
  // The gate the delivery's failure names: a gate the launch recorded may have
  // been answered since, before the delivery stopped for another reason.
  const gate = receipt?.state === "succeeded" ? null : gateNamedBy(receipt?.recovery?.error_code);
  const task = gate && taskPastGate(receipt, gate);
  if (!task) return null;
  const session = launchEvidence(receipt)?.session;
  return [`${STARTED_NOT_WORKING} ${gateGuidance({ gate, agentId: receipt.plan.agentId, sessionId: session?.sessionId, workspaceId: session?.workspaceId,
    backendProfileId: source?.profileId }, presentation)}`, task].join("\n");
}

/** What an agent stopped at `gate` shows a person, and how to show it to them. */
export function gateGuidance({ gate, ...agent }, presentation = null) {
  // The app is where the person answers about a folder.
  const show = gate === "workspace_trust" ? openInApp : waitingTerminalCommands;
  const where = presentation?.state === "opened" ? "Its pane is open in the app." : `Show it to them with ${show(agent)}.`;
  return `${GATE_QUESTIONS[gate]} ${where}`;
}

const WAITING_FOR_FOLDER_TRUST = "agent_spawn_waiting_for_folder_trust";

const waitsForFolderTrust = (receipt) => receipt?.recovery?.error_code === WAITING_FOR_FOLDER_TRUST;

/** Whether a stage's failure code says that the start waits for an answer only a person gives. */
export const waitsForPerson = (code) => code === WAITING_FOR_FOLDER_TRUST || code === FIRST_SETUP_OPEN || gateNamedBy(code) !== null;

/** One sentence that holds wherever the Run is: its receipt doesn't say
 * whether that is a server. A phone hears of either from the app. */
const WHERE_ANSWERED = "They answer in the main window of their Dure app, for a server in the app on the computer that " +
  "added it, once that app is connected, or on the phone paired with that computer.";

/** Whether a Run that has not succeeded was made all the same and only waits:
 * its agent stands at a first-run gate, its Host holds the prompt until the
 * agent takes one, or Dure asks the person about its folder before the start. */
export const startWaits = (receipt) => holdsPrompt(receipt) ||
  receipt?.state !== "succeeded" && waitsForPerson(receipt?.recovery?.error_code);

/** Where a Run stands whose folder the person hasn't trusted, whoever started
 * it: Dure asks them in its own window and starts the agent on their answer,
 * or they said no. Null for any other Run. */
export function folderTrustStanding(receipt) {
  if (waitsForFolderTrust(receipt)) {
    return "The agent has not started: Dure is asking the person whether to trust its folder, and only they can answer. " +
      `${WHERE_ANSWERED} Once they trust it, the agent starts by itself. If its account was ` +
      "removed or signed in again meanwhile, they can only end this start there.";
  }
  if (receipt?.terminalCode !== "agent_spawn_folder_not_trusted") return null;
  const folder = receipt.checkoutRegistration?.instance?.canonicalPath;
  return `The agent did not start, because the person chose not to trust ${typeof folder === "string" ? folder : "its folder"}. ` +
    "Starting an agent there again asks them again.";
}

/** What `dure run` says about such a Run: where it stands, and what to do
 * instead of running the command again while it waits. */
export function folderTrustGuidance({ receipt }) {
  const standing = folderTrustStanding(receipt);
  return waitsForFolderTrust(receipt)
    ? `${standing} Do not run the command again. See where it stands with ${dureCommandLine(["runs", "show", receipt.plan.agentId])}.`
    : standing;
}

/** Why each listed Chat whose prompt waits for its own login waits, in the
 * words the CLI gives that login's failure (#2662). */
export function loginWaitNotices(sessions) {
  return sessions.flatMap(({ chatRuntime: chat }) => {
    const failure = resumeLoginFailure(chat?.reasonCode);
    return failure ? [`${chat.name ?? chat.agentId} is waiting for its account to be signed in again, and a ` +
      `message sent to it waits behind the prompt it has queued. ${ownLoginWords(failure, chat.reasonCheck)}`] : [];
  });
}

/** What a person does about each listed Session whose Agent stands at its
 * provider's folder question. Only text shows these. */
export function folderQuestionNotices(sessions) {
  return sessions.flatMap(({ folderQuestion: question }) =>
    question ? [`${question.name} is waiting at the folder question, which only a person answers. Show it to them with ` +
      `${openInApp(question)}.`] : []);
}
