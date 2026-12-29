import { expect, it } from "vitest";
import { formatRunAccountSwitch } from "../cli/lib/run-account-switch.mjs";
import { parseRunsOptions, RUNS_HELP } from "../cli/lib/runs-command.mjs";

it("prints --anyway exactly once in every state that offers another switch", () => {
  const reference = { name: "Worker", selector: "worker", backendId: "build" };
  const sharesConversations = [{ accountLabel: "Work", keptFolder: "old-work" }];
  const cases = [
    { state: "preview" },
    { state: "not_agreed", sharesConversations },
    { state: "not_shared", sharesConversations },
    { state: "refused", error: { remoteCode: "agent_runtime_source_busy" } },
    { state: "refused", error: { remoteCode: "agent_runtime_source_retained" } },
    { state: "refused", waited: { outcome: "timed_out", backendUnanswered: true, waitedMs: 5000 } },
  ];
  for (const anyway of [true, false]) {
    // These two branches print the exact continuation the collector supplied.
    const start = ["runs", "switch-account", "worker", "--account", "Work", "--confirm-restart",
      ...(anyway ? ["--anyway"] : []), "--backend", "build"];
    for (const state of [...cases,
      { state: "preview", cancels: "Home", continuation: { start } },
      { state: "unconfirmed", waited: { outcome: "answered" }, continuation: { retry: [...start, "--when-idle", "--json"] } },
    ]) {
      const report = { ...state, providerId: "antigravity", account: "Work", anyway };
      const commands = formatRunAccountSwitch(report, reference).split("\n")
        .filter((line) => line.includes("dure runs switch-account "));
      expect(commands, state.state).toHaveLength(state.error?.remoteCode === "agent_runtime_source_busy" ? 2 : 1);
      for (const command of commands) {
        const args = command.split("dure runs ")[1].split(" ");
        expect(args.filter((arg) => arg === "--anyway"), command).toHaveLength(anyway ? 1 : 0);
        expect(parseRunsOptions(args)).toMatchObject({ account: "Work", confirmRestart: true, backend: "build" });
      }
    }
  }
});

it("explains Claude extra usage and the immediate check for stopped agents", () => {
  const help = RUNS_HELP.replace(/\s+/g, " ");
  expect(help).toContain("Claude's general limits alone never block a switch because extra usage may cover them.");
  expect(help).toContain("A stopped agent switches immediately and is checked even with --when-idle.");
});
