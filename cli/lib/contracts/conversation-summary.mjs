import { record } from "./wire-validation.mjs";

/** The provider evidence a timeline keeps a compaction as (dure-app
 * `AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1`). */
const CONVERSATION_SUMMARY_EVIDENCE = "conversation_summary";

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
    (command !== undefined && (typeof command !== "string" || command.trim() === ""))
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

/** The prompts that compactions stand for, by client message id: a summary
 * that holds the command its person typed (`/compact`) is shown in place of
 * the prompt of the same client message id, never after it. `rows` are read
 * with `readConversationSummary`. The desktop chat and `dure transcript`
 * read the rule from here. */
export function summarizedPrompts(rows) {
  const prompts = new Set();
  for (const { item } of rows) {
    if (
      item.body.type === "conversation_summary" &&
      item.body.command !== undefined &&
      typeof item.clientMessageId === "string"
    ) {
      prompts.add(item.clientMessageId);
    }
  }
  return prompts;
}
