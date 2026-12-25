import { describe, expect, test } from "vitest";
import { ScriptedAgent, claudeCall, claudeConversation, codexCall } from "./switch-acceptance-models.mjs";
import { jobCommands, taskMarks, taskPrompt } from "./switch-acceptance-agent.mjs";

const marks = taskMarks("n1");
const inboxTool = "mcp__dure-orchestration__orchestration_events_read";

describe("the stand-in models of the switch acceptance run", () => {
  test("reads Claude Code's notice of an ended background task, and no other reminder", () => {
    const body = { messages: [
      { role: "user", content: [{ type: "text", text: "<system-reminder>\nContents of CLAUDE.md\n</system-reminder>" }, { type: "text", text: "the task" }] },
      { role: "assistant", content: [{ type: "text", text: "The job is still running." }] },
      { role: "user", content: [{ type: "text", text: "<system-reminder>\n<task-notification>\n<status>completed</status>\n</task-notification>\n</system-reminder>" }] },
    ] };
    expect(claudeConversation(body).map((entry) => [entry.from, entry.text.slice(0, 30)])).toEqual([
      ["person", "the task"],
      ["agent", "The job is still running."],
      ["person", "<system-reminder>\n<task-notifi"],
    ]);
  });

  test("leaves out the context Claude Code sends as a system message after the person's words", () => {
    const body = { messages: [
      { role: "user", content: [{ type: "text", text: "the task" }] },
      { role: "assistant", content: [{ type: "text", text: "The job is still running." }] },
      { role: "user", content: [{ type: "text", text: "<system-reminder>\nThe session context was re-read\n</system-reminder>" },
        { type: "text", text: "continue where you left off" }] },
      { role: "system", content: [{ type: "text", text: "SessionStart hook additional context: Dure inbox" }] },
    ] };
    expect(claudeConversation(body).map((entry) => [entry.from, entry.text])).toEqual([
      ["person", "the task"],
      ["agent", "The job is still running."],
      ["person", "continue where you left off"],
    ]);
  });

  test("loads a deferred inbox tool with ToolSearch before it calls it", () => {
    const read = { inbox: {} };
    expect(claudeCall(read, [{ name: inboxTool }], marks, [])).toEqual({ name: inboxTool, input: { includeInteractions: true } });
    expect(claudeCall(read, [{ name: "ToolSearch" }], marks, [])).toEqual({
      name: "ToolSearch", input: { query: `select:${inboxTool}`, max_results: 1 }, kind: "load inbox tool",
    });
    const loaded = [{ from: "tool", text: "loaded", call: { name: "ToolSearch", input: {} } }];
    expect(claudeCall(read, [{ name: "ToolSearch" }], marks, loaded)).toEqual({ name: inboxTool, input: { includeInteractions: true } });
    expect(claudeCall(read, [{ name: "Bash" }], marks, [])).toBeNull();
    // Any other tool is asked for by its own name, and loaded the same way.
    const tool = { tool: { name: "CronCreate", input: { cron: "* * * * *" } } };
    expect(claudeCall(tool, [{ name: "CronCreate" }], marks, [])).toEqual({ name: "CronCreate", input: { cron: "* * * * *" } });
    expect(claudeCall(tool, [{ name: "ToolSearch" }], marks, [])).toMatchObject({
      name: "ToolSearch", input: { query: "select:CronCreate", max_results: 1 },
    });
    expect(claudeCall(tool, [{ name: "ToolSearch" }], marks, loaded)).toEqual({ name: "CronCreate", input: { cron: "* * * * *" } });
    expect(claudeCall(tool, [{ name: "Bash" }], marks, [])).toBeNull();
  });

  test("calls Codex's MCP tools in the namespace it offers them in", () => {
    const read = { inbox: {} };
    const namespace = { type: "namespace", name: "mcp__dure_orchestration", tools: [{ type: "function", name: "orchestration_events_read" }] };
    expect(codexCall(read, [{ type: "function", name: "exec_command" }, namespace], marks)).toEqual({
      name: "orchestration_events_read", namespace: "mcp__dure_orchestration", input: { includeInteractions: true },
    });
    expect(codexCall(read, [{ type: "function", name: "mcp__dure-orchestration__orchestration_events_read" }], marks))
      .toEqual({ name: "mcp__dure-orchestration__orchestration_events_read", input: { includeInteractions: true } });
    expect(codexCall(read, [{ type: "function", name: "exec_command" }], marks)).toBeNull();
  });

  test("keeps each request the old account's limit refused, once its time has come", () => {
    let ended = false;
    const agent = new ScriptedAgent({ marks, polls: 0, commands: jobCommands(marks, "/p/f", { seconds: 60, detached: false }),
      limit: { account: "ada", after: () => ended } });
    expect(agent.limited("ada")).toBe(false);
    ended = true;
    expect([agent.limited("ada"), agent.limited("bea")]).toEqual([true, false]);
    agent.refused([{ from: "person", text: "QA-QUIET: you are the manager." }], "ada");
    agent.refused([{ from: "person", text: taskPrompt(marks) }], "ada");
    expect(agent.steps.map((step) => [step.kind, step.account])).toEqual([["limit", "ada"]]);
  });
});
