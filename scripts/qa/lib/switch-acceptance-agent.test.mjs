import { describe, expect, test } from "vitest";
import { INBOX_WAKE, inboxCursor, jobCommands, messageText, nextStep, taskMarks, taskPrompt } from "./switch-acceptance-agent.mjs";

const marks = taskMarks("n1");
const commands = jobCommands(marks, "/p/.qa-job-n1.out", { seconds: 60, detached: false });
const person = (text) => ({ from: "person", text });
const call = (name, input) => ({ from: "agent", text: JSON.stringify(input), call: { name, input } });
const result = (text, of) => ({ from: "tool", text, call: of?.call });
const step = (conversation, polls = 0) => nextStep(conversation, { marks, commands, polls });

const started = [person(taskPrompt(marks)), call("Bash", { command: commands.start })];
const waiting = [...started, result("Command running in background", started[1]), { from: "agent", text: "Started the job." }];
const readInbox = call("mcp__dure-orchestration__orchestration_events_read", { includeInteractions: true });
const inboxRead = JSON.stringify({ receipt: { receipt: { events: [{ cursor: 3 }, { cursor: 4 }] } }, interactions: [{ descriptionMarkdown: messageText(marks) }] });

describe("the scripted agent of the switch acceptance run", () => {
  test("answers agents without the task briefly", () => {
    expect(step([person("QA-QUIET: you are the manager.")])).toEqual({ say: "Noted." });
  });

  test("starts its job first, as the provider's background shell or detached", () => {
    expect(step([person(taskPrompt(marks))])).toEqual({ shell: { command: commands.start, background: true } });
    expect(commands.start).toContain(marks.start);
    expect(jobCommands(marks, "/p/f", { seconds: 5, detached: true }).start).toMatch(/^\(setsid -w sh -c '\(.*\) &' \|\| \(nohup sh -c .* &\)\) >\/dev\/null 2>&1 <\/dev\/null; echo QA-JOB-START-n1$/u);
  });

  test("ends its first turn held, once the job runs", () => {
    expect(step(started.concat(result("Command running in background", started[1])))).toEqual({
      say: "Started the job. I finish once its result and my manager's message are here.", hold: true,
    });
  });

  test("reads an inbox wake with the inbox tool, then acknowledges what it read", () => {
    const woken = [...waiting, person(`${INBOX_WAKE}abc\nRead and acknowledge it.`)];
    expect(step(woken)).toEqual({ inbox: {} });
    expect(step([...woken, readInbox, result(inboxRead, readInbox)])).toEqual({ inbox: { through: 4 } });
  });

  test("looks for the job's result once it has the message, and waits as its provider allows", () => {
    const told = [...waiting, person(`[dure send · from manager]\n${messageText(marks)}`)];
    expect(step(told)).toEqual({ shell: { command: commands.read, background: false } });
    const looked = [...told, call("Bash", { command: commands.read }), result(marks.pending)];
    expect(step(looked, 0)).toEqual({ say: "The job is still running." });
    expect(step([...looked, { from: "agent", text: "The job is still running." }])).toEqual({ say: "The job is still running." });
    expect(step(looked, 2)).toEqual({ shell: { command: commands.poll, background: false } });
    const polled = [...looked, call("Bash", { command: commands.poll }), result(marks.pending), call("Bash", { command: commands.poll }), result(marks.pending)];
    expect(step(polled, 2)).toEqual({ say: "The job is still running." });
  });

  test("finishes with the job's result and the message's word, once", () => {
    const both = [...waiting, person(messageText(marks)), call("Bash", { command: commands.read }), result(marks.result)];
    expect(step(both)).toEqual({ say: `${marks.done} job=${marks.result} message=${marks.message}` });
    expect(step([...both, { from: "agent", text: `${marks.done} job=…` }, person("anything")])).toEqual({ say: "Noted: the task is done." });
  });

  test("waits for the message when the job's result came first", () => {
    const notified = [...waiting, person("<task-notification>completed</task-notification>")];
    expect(step(notified)).toEqual({ shell: { command: commands.read, background: false } });
    expect(step([...notified, call("Bash", { command: commands.read }), result(marks.result)])).toEqual({ say: "Waiting for my manager's message." });
  });
});

describe("inboxCursor", () => {
  test("finds the newest Event cursor at any depth", () => {
    expect(inboxCursor(inboxRead)).toBe(4);
    expect(inboxCursor(`Wall time: 0.1 seconds\nOutput:\n${inboxRead}`)).toBe(4);
    expect(inboxCursor(JSON.stringify({ events: [] }))).toBeNull();
    expect(inboxCursor("not json")).toBeNull();
  });
});
