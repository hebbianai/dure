// The cases of the account-switch acceptance run (#2675). The run executes
// them, and its report accepts no other names.

/** `limit`: the old account reaches its usage limit when the job ends, so the
 * turn that would read the job's result stops there. */
export const CASES = Object.freeze([
  { name: "claude-terminal", provider: "claude", runtime: "terminal" },
  { name: "claude-chat", provider: "claude", runtime: "chat" },
  { name: "codex-terminal", provider: "codex", runtime: "terminal" },
  { name: "codex-chat", provider: "codex", runtime: "chat" },
  { name: "claude-terminal-limit", provider: "claude", runtime: "terminal", limit: true },
  { name: "claude-chat-limit", provider: "claude", runtime: "chat", limit: true },
]);

/** What a case can come to (switch-acceptance-verdict.mjs). */
export const OUTCOMES = Object.freeze(["passed", "not_switched", "failed"]);
