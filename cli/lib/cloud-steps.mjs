// What `dure run` says when a cloud start is missing a step that only the
// person can do: the step, what it opens, and what to know before agreeing.
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { hostSignInCommand } from "./accounts-by-hand.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";

const TASK_LIMIT = "Codex Cloud can't take more tasks on this login right now.";

export function taskLimit(alternative) {
  return TASK_LIMIT + (isDureDomainIdV1(alternative) ? ` Login “${alternative}” has room.` : "");
}

export function cloudStartRefused(detail, alternative, suppliedKey) {
  const reason = "Codex Cloud didn't start this task." + (detail ? ` Codex said: “${detail}”` : "");
  const login = isDureDomainIdV1(alternative)
    ? ` Login “${alternative}” has room. To start it there, run the same command with --account ${alternative}.` : "";
  return reason + login + (suppliedKey ? " Use a new --idempotency-key." : "");
}

const CLOUDS = {
  codex: { name: "Codex Cloud", company: "OpenAI", page: "Codex" },
  claude: { name: "Claude's cloud", company: "Anthropic", page: "https://claude.ai/code" },
};

const signIn = (providerId, account) => account
  ? `sign in to account ${account} again (see dure accounts help)`
  : `sign in on the backend's computer with ${hostSignInCommand(providerId)}`;

const STEPS = {
  cloud_sign_in: { providerId: "codex", step: (account) =>
    `Codex needs a ChatGPT sign-in that may use Codex Cloud, not an API key: ${signIn("codex", account)}.` },
  cloud_environment_unavailable: { providerId: "codex", step: (account, backend) =>
    "the environment isn't published, or this account can't use it. Publish it, or create one at " +
    "https://chatgpt.com/cloud-environments/new and connect GitHub there if it asks. " +
    (account
      ? `See the published ones with ${dureCommandLine(["run", "--cloud", "--list-environments", "--account", account,
        ...(backend ? ["--backend", backend] : [])])} and choose one with --env NAME.`
      : "Choose it with --env and its complete published ID.") },
  cloud_claude_login: { providerId: "claude", step: (account) =>
    `Claude Code needs a sign-in that may use cloud sessions: ${signIn("claude", account)}.` },
  cloud_claude_github: { providerId: "claude", step: () =>
    "GitHub CLI on the backend's computer couldn't read this repository. Check that gh is installed there, that the " +
    "computer is online, and that gh auth login was done with a GitHub account that may read the repository." },
};

/** The step that `code` stands for, for a start on `executionProfile`. */
export function cloudStep(code, executionProfile, backend) {
  if (!Object.hasOwn(STEPS, code)) return undefined;
  const { providerId, step } = STEPS[code];
  const { name, company } = CLOUDS[providerId];
  const account = executionProfile?.kind === "credential_reference" ? executionProfile.reference_id : undefined;
  return [
    `${name} couldn't start this task: ${step(account, backend)}`,
    `Only a person does this step. An agent asks its person once and leaves the step to them. After it, this and later ` +
      `tasks can run in ${name} instead of on this computer. Their code goes to ${company}, and they use up that account's usage.`,
  ].join("\n");
}

/** The same for a recorded Run. One whose agent didn't launch goes on with its
 * key. A refused first message isn't sent again, so that work needs a new Run. */
export function cloudStepGuidance({ receipt, source, cloudRefusal }) {
  const { recovery, plan } = receipt ?? {};
  const request = plan?.request;
  if (request?.worktree?.kind !== "cloud") return null;
  if (recovery?.error_code === "cloud_start_refused") {
    return cloudStartRefused(recovery.error_detail, cloudRefusal?.alternative, cloudRefusal?.suppliedKey);
  }
  if (recovery?.error_code === "cloud_task_limit") {
    return recovery.error_detail ? "This task limit is separate from weekly usage." : TASK_LIMIT;
  }
  const step = cloudStep(recovery?.error_code, request.executionProfile, source?.profileId);
  if (!step) return null;
  const { page } = CLOUDS[STEPS[recovery.error_code].providerId];
  return `${step}\n${(recovery.stage ?? recovery.inputs?.stage) === "structured_prompt_delivery"
    ? `Then run the command again with a new --idempotency-key, or without one, unless ${page} already shows this task.`
    : `Then run the same command with --idempotency-key ${request.idempotencyKey}.`}`;
}
