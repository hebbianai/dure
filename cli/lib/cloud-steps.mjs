// What `dure run` says when a cloud start is missing a step that only the
// person can do: the step, what it opens, and what to know before agreeing.
import { hostSignInCommand } from "./accounts-by-hand.mjs";

const CLOUDS = {
  codex: { name: "Codex Cloud", company: "OpenAI" },
  claude: { name: "Claude's cloud", company: "Anthropic" },
};

const signIn = (providerId, registered) => registered
  ? "sign that account in again (see dure accounts help)"
  : `sign in on the backend's computer with ${hostSignInCommand(providerId)}`;

const STEPS = {
  cloud_sign_in: { providerId: "codex", step: (registered) =>
    `Codex needs a ChatGPT sign-in that may use Codex Cloud. An API key can't: ${signIn("codex", registered)}` },
  cloud_environment_unavailable: { providerId: "codex", step: () =>
    "the environment isn't published, or this account can't use it. Create or publish one at " +
    "https://chatgpt.com/cloud-environments/new and connect GitHub there if it asks. " +
    "dure run --cloud --list-environments shows the published ones" },
  cloud_claude_login: { providerId: "claude", step: (registered) =>
    `Claude Code needs a sign-in that may use cloud sessions: ${signIn("claude", registered)}` },
  cloud_claude_github: { providerId: "claude", step: () =>
    "GitHub CLI on the backend's computer can't read this repository. Sign in there with gh auth login, " +
    "with a GitHub account that can" },
};

/** The step that `code` stands for, for a start on `executionProfile`. */
export function cloudStep(code, executionProfile) {
  if (!Object.hasOwn(STEPS, code)) return undefined;
  const { providerId, step } = STEPS[code];
  const { name, company } = CLOUDS[providerId];
  return [
    `${name} is missing a step, so the task didn't start: ${step(executionProfile?.kind === "credential_reference")}.`,
    `Only a person does this step. An agent asks its person once and leaves the step to them. After it, this and later ` +
      `tasks can run in ${name} instead of on this computer. Their code goes to ${company}, and they use up that account's usage.`,
  ].join("\n");
}

/** The same for a recorded Run whose first message was refused. That message
 * isn't sent again, so the work needs a new Run. */
export function cloudStepGuidance({ receipt }) {
  const recovery = receipt?.recovery;
  const request = receipt?.plan?.request;
  if (request?.worktree?.kind !== "cloud") return null;
  const step = cloudStep(recovery?.error_code, request.executionProfile);
  return step ? `${step}\nThen run the command again with a new --idempotency-key, or without one.` : null;
}
