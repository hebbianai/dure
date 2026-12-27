// What became of the first prompt an agent's Host held for its start (#4363):
// its Run's receipt says for good that it is held.
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { runCommandLine } from "./run-reference.mjs";
import { freshPrompt } from "./session-runtime-projection.mjs";

const CAPABILITY = "agent_spawn.first_prompt.v1";

/**
 * A `requestBackend` for one read of a Run's receipt that also asks what
 * became of its first prompt, and `answer()` for what the backend said:
 * `{ state }` as freshPrompt reads it, or `unknown` once its Host stopped
 * before anyone heard. Nothing where the backend is older, or says what this
 * client doesn't know. The rest of the answer passes through.
 */
export function askingFirstPrompt(requestBackend = performBackendProfileRequest) {
  let said;
  return {
    answer: () => said?.state === "unknown" ? { state: "unknown" } : freshPrompt(said) ?? undefined,
    async requestBackend(profile, request, options) {
      if (profile.expected?.capabilities?.includes(CAPABILITY) !== true) return requestBackend(profile, request, options);
      const response = await requestBackend(profile, { ...request,
        requiredCapabilities: [...request.requiredCapabilities, CAPABILITY],
        body: { ...request.body, observeFirstPrompt: true } }, options);
      const { firstPrompt, ...result } = response.result ?? {};
      said = firstPrompt;
      return { ...response, result };
    },
  };
}

/** What `dure runs show` says of a first prompt its Agent never got, by why. */
const NEVER_GOT = {
  person_prompt: (name) => `${name} didn't get its first prompt: something was typed in its terminal before it could be sent. ` +
    "Send it again if you still want it.",
  agent_exited: (name) => `${name} didn't get its first prompt: it ended before it could take it. Resume it, then send it again.`,
  write_failed: (name) => `${name} didn't get its first prompt: Dure couldn't type it into its terminal. Send it again.`,
};

/** What became of the prompt the Agent's Host held, where the receipt says for
 * good that it holds it, and the commands that send one again that the Agent
 * never got, or may not have. Dure keeps no copy of it to send. */
export function firstPromptLines(firstPrompt, { name, selector, backendId }) {
  if (!firstPrompt) return [];
  if (firstPrompt.state === "held") return ["First prompt: Dure still holds it and types it once the agent can take it."];
  if (firstPrompt.state === "written") return ["First prompt: it has been typed into the agent's terminal since."];
  const reference = { selector, backendId };
  const send = dureCommandLine(["send", ...(backendId ? ["--backend", backendId] : []), selector, "--file"]);
  return [
    firstPrompt.state === "unknown" ? `${name} may not have received its first prompt. You can send it again.`
      : NEVER_GOT[firstPrompt.reason](name),
    ...(firstPrompt.reason === "agent_exited" ? [`Resume it: ${runCommandLine(reference, "resume")}`] : []),
    `Send it again: ${send} PROMPT_FILE (a file with the prompt's text, of which Dure keeps no copy)`,
  ];
}
