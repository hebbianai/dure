import { record } from "./wire-validation.mjs";

/** The provider evidence a timeline keeps a compaction as (dure-app
 * `AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1`). */
const CONVERSATION_SUMMARY_EVIDENCE = "conversation_summary";

const WHITE_SPACE = /^\p{White_Space}$/u;

/** `text` without the Unicode White_Space around it, as Rust's `str::trim`
 * reads it: `String.prototype.trim` also drops U+FEFF and keeps U+0085. A
 * scan, not one pattern: a pattern anchored at the end tries every start, so
 * a long run of spaces inside a message would take seconds. White_Space is
 * all in the Basic Multilingual Plane, so code units do. */
function trimmed(text) {
  let start = 0;
  let end = text.length;
  while (start < end && WHITE_SPACE.test(text[start])) start++;
  while (end > start && WHITE_SPACE.test(text[end - 1])) end--;
  return text.slice(start, end);
}

/** A timeline row's body as a reader shows it: a compaction's evidence as a
 * summary of its own (`{type: "conversation_summary", markdown, trigger?,
 * command?}`, dure-app `AgentConversationSummaryV1`), any other body as it
 * is. Evidence of that kind whose value a reader cannot read stays evidence,
 * which no reader shows; it never fails the page. */
export function readConversationSummary(body) {
  if (!record(body) || body.type !== "provider_evidence" || body.kind !== CONVERSATION_SUMMARY_EVIDENCE) {
    return body;
  }
  const value = record(body.value) ? body.value : {};
  const { markdown, trigger, command } = value;
  if (
    typeof markdown !== "string" ||
    Object.keys(value).some((key) => !["markdown", "trigger", "command"].includes(key)) ||
    (trigger !== undefined && trigger !== "manual" && trigger !== "auto") ||
    (command !== undefined && (typeof command !== "string" || trimmed(command) === ""))
  ) {
    return body;
  }
  return {
    type: "conversation_summary",
    markdown,
    ...(trigger === undefined ? {} : { trigger }),
    ...(command === undefined ? {} : { command }),
  };
}

/** `command` when the person told it more than its name, which says it all
 * otherwise: what a summary's row opens onto above the summary. */
export function commandWithInstructions(command) {
  return /\S\s+\S/u.test(command ?? "") ? trimmed(command) : undefined;
}

/** Whether a row is a prompt a compaction stands for: a summary that holds
 * the command its person typed (`/compact`) is shown in place of the message
 * that is that command, under the same client message id, never after it.
 * Any other message of that id stays. `rows` are read with
 * `readConversationSummary`. The desktop chat, `dure transcript` and the
 * phone's chat read the rule from here. */
export function summarizedPrompt(rows) {
  const commands = new Map();
  for (const { item } of rows) {
    if (
      item.body.type === "conversation_summary" &&
      item.body.command !== undefined &&
      typeof item.clientMessageId === "string"
    ) {
      commands.set(item.clientMessageId, trimmed(item.body.command));
    }
  }
  return (item) =>
    commands.size > 0 &&
    item.body.type === "message" &&
    item.body.role === "user" &&
    typeof item.clientMessageId === "string" &&
    commands.get(item.clientMessageId) === trimmed(item.body.markdown);
}
