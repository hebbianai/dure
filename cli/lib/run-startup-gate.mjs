/** The first-run gates a provider can stop a Run's prompt at. */
export const STARTUP_GATES = ["workspace_trust", "login"];

/** The gate a prompt delivery that stopped at one names. */
const PROMPT_DELIVERY_GATES = {
  agent_spawn_prompt_behind_login: "login",
  agent_spawn_prompt_behind_workspace_trust: "workspace_trust",
};

/**
 * The first-run gate a Run that has not succeeded is stopped at: `login` (the
 * account's login is missing or expired, so Codex shows its sign-in screen or
 * Claude fails its first turn at sign-in) or `workspace_trust` (Claude's
 * folder-trust prompt). Its runtime launch records a gate it saw before the
 * prompt; a gate the provider met only after taking a typed prompt, as Claude
 * meets its sign-in, is named by the prompt delivery it stopped. Null for a
 * succeeded Run, whose gate was answered, and for a receipt that recorded no
 * known gate.
 */
export function stoppedAtStartupGate(receipt) {
  if (receipt?.state === "succeeded" || !Array.isArray(receipt?.completed)) return null;
  const kind = receipt.completed.find((stage) => stage?.stage === "runtime_launch")
    ?.evidence?.startup_gate?.kind ?? PROMPT_DELIVERY_GATES[receipt.recovery?.error_code];
  return STARTUP_GATES.includes(kind) ? kind : null;
}
