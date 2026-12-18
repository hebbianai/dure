/** The SessionStart hook `dure hooks install` registered before 2026-08-27.
 * `dure hooks uninstall` takes it out. */
export const CHECKPOINT_HOOK_COMMAND = "dure checkpoint --hook-json";

/** The providers it was registered with, and the settings file of each. */
export const HOOK_PROVIDERS = Object.freeze([
  { id: "claude", label: "Claude Code", directory: ".claude", file: "settings.json" },
  { id: "codex", label: "Codex", directory: ".codex", file: "hooks.json" },
  // Gemini keeps hooks in its general settings.json beside theme and account
  // settings, so only the hook entry itself may change.
  { id: "gemini", label: "Gemini", directory: ".gemini", file: "settings.json" },
]);
