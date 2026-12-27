// What became of the first prompt an agent's Host held for its start (#4363):
// its Run's receipt says for good that it is held.
import { readFileSync } from "node:fs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { runCommandLine } from "./run-reference.mjs";
import { freshPrompt } from "./session-runtime-projection.mjs";

const words = JSON.parse(readFileSync(new URL("./first-prompt-words.json", import.meta.url), "utf8"));

export const firstPromptAnswer = (said) => said?.state === "unknown" ? { state: "unknown" } : freshPrompt(said) ?? undefined;
const CAPABILITY = "agent_spawn.first_prompt.v1";
export const supportsFirstPrompt = (profile) => profile.expected?.capabilities?.includes(CAPABILITY) === true;

/**
 * A `requestBackend` for one call that also asks what
 * became of its first prompt, and `answer()` for what the backend said:
 * `{ state }` as freshPrompt reads it, or `unknown` once its Host stopped
 * before anyone heard. Nothing where the backend is older, or says what this
 * client doesn't know. The rest of the answer passes through.
 */
export function askingFirstPrompt(requestBackend = performBackendProfileRequest) {
  let said, settlement, epoch;
  return {
    answer: () => firstPromptAnswer(said),
    settlement: () => settlement,
    epoch: () => epoch,
    async requestBackend(profile, request, options) {
      if (!supportsFirstPrompt(profile)) return requestBackend(profile, request, options);
      const response = await requestBackend(profile, { ...request,
        requiredCapabilities: [...request.requiredCapabilities, CAPABILITY],
        ...(request.operation === "agent_spawn.status" ? { body: { ...request.body, observeFirstPrompt: true } } : {}) }, options);
      const { firstPrompt, settlement: reading, ...result } = response.result ?? {};
      said = firstPrompt;
      settlement = firstPrompt?.settlement ?? reading;
      epoch = result.session?.terminal_epoch;
      return { ...response, result };
    },
  };
}

/** One set of words for the Host's answer, also read by hmux and child notices. */
export function firstPromptLines(firstPrompt, { name = "The agent", selector, backendId, workspaceId }, later) {
  if (!firstPrompt) return [];
  const template = words[firstPrompt.reason ?? firstPrompt.state];
  const history = later && later !== "launch_failed" && later !== "unobservable" && ["let_go", "unknown"].includes(firstPrompt.state);
  const line = (history ? template.split(". ")[0] + "." : template).replace("{name}", () => name);
  if (firstPrompt.reason === "person_prompt" && ["completed", "turn_completed"].includes(later))
    return [line + " The finished turn may belong to the message the person typed first."];
  if (history || firstPrompt.state === "held" || firstPrompt.state === "written") return [line];
  const reference = { selector, backendId };
  // --backend forces inbox delivery, which a local terminal may not support.
  const send = dureCommandLine(["send", ...(backendId && backendId !== "local" ? ["--backend", backendId] : []), selector,
    ...(workspaceId ? ["--workspace", workspaceId] : []), "--file"]);
  return [
    line,
    ...(firstPrompt.reason === "agent_exited" && !workspaceId ? [`Resume it: ${runCommandLine(reference, "resume")}`] : []),
    `Send it again: ${send} PROMPT_FILE (a file with the prompt's text, of which Dure keeps no copy)`,
  ];
}
