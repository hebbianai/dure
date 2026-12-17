// First-run prompts a provider stops at before it reads anything, including a
// prompt handed to its launch command: the folder-trust prompt of Claude and
// Antigravity, Codex's sign-in screen and Claude's one-time question whether to
// turn on Code Mode.
export const STARTUP_GATES = ["workspace_trust", "login", "code_mode"];

/** The gate a prompt delivery that stopped at one names. */
const PROMPT_DELIVERY_GATES = {
  agent_spawn_prompt_behind_code_mode: "code_mode",
  agent_spawn_prompt_behind_login: "login",
  agent_spawn_prompt_behind_workspace_trust: "workspace_trust",
};

/**
 * The first-run gate a Run that has not succeeded is stopped at: `login` (the
 * account's login is missing or expired, so Codex shows its sign-in screen or
 * Claude fails its first turn at sign-in), `workspace_trust` (the provider's
 * folder-trust prompt) or `code_mode` (Claude's one-time Code Mode question).
 * Its runtime launch records a gate it saw before the
 * prompt; a gate the provider met only after taking a typed prompt, as Claude
 * meets its sign-in, is named by the prompt delivery it stopped. Null for a
 * succeeded Run, whose gate was answered, and for a receipt that recorded no
 * known gate.
 */
export function stoppedAtStartupGate(receipt) {
  return receipt?.state === "succeeded" ? null : recordedStartupGate(receipt);
}

/** The first-run gate a Run's receipt names, answered since or not: a Run
 * without a prompt succeeds while its provider still stands at one. */
export function recordedStartupGate(receipt) {
  if (!Array.isArray(receipt?.completed)) return null;
  const kind = receipt.completed.find((stage) => stage?.stage === "runtime_launch")
    ?.evidence?.startup_gate?.kind ?? PROMPT_DELIVERY_GATES[receipt.recovery?.error_code];
  return STARTUP_GATES.includes(kind) ? kind : null;
}

/** What a person does about each listed Session whose Agent stands at its
 * provider's folder question. `backendId` is the backend the listing was read
 * through, if one was; a row that names its own backend uses that. */
export function folderQuestionNotices(sessions, backendId) {
  return sessions.flatMap(({ folderQuestion: question, backendProfileId = backendId }) => {
    if (!question) return [];
    const open = `dure runs open ${question.agentId} --space SPACE${backendProfileId ? ` --backend ${backendProfileId}` : ""}`;
    return [`${question.name} is waiting at the folder question. A person answers it in the agent's pane (${open}).`];
  });
}
