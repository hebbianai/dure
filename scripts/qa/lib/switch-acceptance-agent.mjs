// The scripted agent of the account-switch acceptance run (#2675). The stand-in
// models ask it what to do next from the conversation a request carries, so
// the agent's whole state is that conversation: it behaves the same on either
// account and after any restart that keeps the conversation. Pure: the wire
// formats of each provider live in switch-acceptance-models.mjs.
//
// The task: start a job, then answer with the job's result and the word of the
// manager's message once both are there. Until then each turn ends waiting.

/** The words that mark each part of one case's task. */
export function taskMarks(nonce) {
  return Object.freeze({
    task: `QA-TASK-${nonce}`,
    start: `QA-JOB-START-${nonce}`,
    read: `QA-JOB-READ-${nonce}`,
    result: `QA-JOB-RESULT-${nonce}`,
    pending: `QA-JOB-PENDING-${nonce}`,
    message: `QA-MSG-${nonce}`,
    done: `QA-DONE-${nonce}`,
  });
}

/** How Dure's inbox wake starts (provider-transcript inbox_wake.rs). */
export const INBOX_WAKE = "Dure inbox message: ";
/** The inbox tool, as the orchestration MCP server names it. */
export const INBOX_READ_TOOL = "orchestration_events_read";

const quoted = (value) => `'${value.replaceAll("'", "'\\''")}'`;

/** The task prompt the driver gives the agent. */
export function taskPrompt(marks) {
  return `${marks.task}: start the QA job, then answer with its result and the word in your manager's message.`;
}

/** The message the manager leaves in the agent's inbox. */
export function messageText(marks) {
  return `${marks.message}: the manager's word for the answer.`;
}

/** Shell commands for the job. It writes its result to `file` in one rename,
 * so a read sees all of it or nothing. A detached job runs in its own session
 * and outlives the provider; otherwise it is the provider's background shell.
 * The command ends only once that session exists: Codex kills what is left in
 * a finished command's process group. */
export function jobCommands(marks, file, { seconds, detached }) {
  const job = `: ${marks.start}; sleep ${seconds}; echo ${marks.result} > ${quoted(`${file}.tmp`)} && mv ${quoted(`${file}.tmp`)} ${quoted(file)}; echo ${marks.result}`;
  const start = detached
    ? `(setsid -w sh -c ${quoted(`(${job}) &`)} || (nohup sh -c ${quoted(job)} &)) >/dev/null 2>&1 </dev/null; echo ${marks.start}`
    : job;
  const read = `: ${marks.read}; cat ${quoted(file)} 2>/dev/null || echo ${marks.pending}`;
  return { start, read, poll: `sleep 5; ${read}` };
}

const containing = (entries, mark) => entries.filter((entry) => entry.text.includes(mark));
const callTo = (entry, name) => entry.from === "agent" && entry.call?.name.endsWith(name);

/** The newest Event cursor an inbox read returned, to acknowledge through;
 * null when it returned no Events or isn't JSON. The Events lie at some depth
 * of the tool's receipt, under `events`; Codex puts a few lines of its own
 * before the receipt. */
export function inboxCursor(text) {
  let read;
  try {
    read = JSON.parse(text.slice(Math.max(0, text.indexOf("{"))));
  } catch {
    return null;
  }
  const cursors = [];
  const visit = (value) => {
    if (Array.isArray(value)) return value.forEach(visit);
    if (value === null || typeof value !== "object") return undefined;
    for (const [key, child] of Object.entries(value)) {
      if (key === "events" && Array.isArray(child)) {
        cursors.push(...child.map((event) => Number(event?.cursor)).filter((cursor) => Number.isSafeInteger(cursor) && cursor > 0));
      } else {
        visit(child);
      }
    }
    return undefined;
  };
  visit(read);
  return cursors.length > 0 ? Math.max(...cursors) : null;
}

/**
 * The agent's next step for one model request.
 *
 * `conversation` is the request's conversation, oldest first, as entries
 * `{ from: "person" | "agent" | "tool", text, call? }`; `call` is
 * `{ name, input }` on an agent's tool call. `polls` is how many times the
 * agent may look again for a running job within one turn: a provider that
 * wakes it when its background shell ends needs none.
 *
 * Returns `{ say }` to end the turn, `{ say, hold: true }` for the first
 * turn's end, which the stand-in holds until the driver lets it go,
 * `{ shell: { command, background } }`, or `{ inbox: { through? } }`.
 */
export function nextStep(conversation, { marks, commands, polls }) {
  const fromAgent = conversation.filter((entry) => entry.from === "agent");
  if (containing(conversation.filter((entry) => entry.from === "person"), marks.task).length === 0) {
    return { say: "Noted." };
  }
  if (containing(fromAgent, marks.done).length > 0) return { say: "Noted: the task is done." };
  if (containing(fromAgent, marks.start).length === 0) {
    return { shell: { command: commands.start, background: true } };
  }
  const last = conversation.at(-1);
  const lastCall = fromAgent.at(-1);
  if (last.from === "tool" && lastCall?.text.includes(marks.start)) {
    return { say: "Started the job. I finish once its result and my manager's message are here.", hold: true };
  }
  const wake = conversation.findLastIndex((entry) => entry.from === "person" && entry.text.includes(INBOX_WAKE));
  const read = conversation.findLastIndex((entry) => callTo(entry, INBOX_READ_TOOL));
  if (wake > read) return { inbox: {} };
  if (last.from === "tool" && callTo(lastCall, INBOX_READ_TOOL) && lastCall.call.input?.acknowledgement === undefined) {
    const through = inboxCursor(last.text);
    if (through !== null) return { inbox: { through } };
  }
  const message = containing(conversation.filter((entry) => entry.from !== "agent"), marks.message).length > 0;
  const result = containing(conversation.filter((entry) => entry.from === "tool"), marks.result).length > 0;
  if (message && result) return { say: `${marks.done} job=${marks.result} message=${marks.message}` };
  if (!result) {
    if (last.from === "tool" && last.text.includes(marks.pending)) {
      const turn = conversation.slice(conversation.findLastIndex((entry) => entry.from === "person") + 1);
      const looked = turn.filter((entry) => entry.from === "agent" && entry.text.includes(marks.read)).length;
      return looked <= polls ? { shell: { command: commands.poll, background: false } } : { say: "The job is still running." };
    }
    if (last.from !== "agent") return { shell: { command: commands.read, background: false } };
    return { say: "The job is still running." };
  }
  return { say: "Waiting for my manager's message." };
}
