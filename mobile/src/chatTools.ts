/**
 * The tool calls between an agent's messages, as both phone chats show them
 * (#2015): one compact row for each run of calls between two messages, as
 * the desktop collapses them, opening onto each call by name and state.
 *
 * A terminal agent's calls come with its transcript answers by name and state
 * only (Rust `ConversationTool`, the privacy ruling of #359), placed among
 * the messages; they are checked and joined across appended answers by the
 * desktop's own rules (`@/lib/agents/chat/transcriptToolCalls`). A chat-owned
 * agent's come as timeline rows (`agentChat.ts`). Everything here is a
 * function of its input; `chatToolRun.ts` draws a run.
 */

import {
  joinedTranscriptToolCalls,
  type ProviderToolCall,
  shownToolCallState,
} from "@/lib/agents/chat/transcriptToolCalls";
import { summarizeToolBurst, type ToolBurstCategory } from "@/lib/agents/chat/toolBurstPresentation";
import { presentToolRow } from "@/lib/agents/chat/toolRowPresentation";
import type { ConversationEntry } from "./conversationEntryWire";
import type { ConversationTranscriptAnswer } from "./ipc";

/** One call as a run's row draws it. `key` tells it from the other calls of its conversation. */
export interface ToolRunCall {
  readonly key: string;
  /** The provider's tool name or item kind, as it sent it. */
  readonly name: string;
  readonly state: string;
}

/** Consecutive calls between two rows of a chat, drawn as one. */
export interface ToolRun {
  readonly calls: readonly ToolRunCall[];
}

type Answer = Pick<ConversationTranscriptAnswer, "entries" | "tools" | "tool_results">;

function record(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : undefined;
}

/** The answer's calls in the shape the shared rules check; anything else is left for them to drop. */
function answerCalls(tools: unknown): unknown[] {
  if (!Array.isArray(tools)) return [];
  return tools.map((tool) => {
    const fields = record(tool);
    return fields && { afterEntries: fields.after_entries, callId: fields.id, name: fields.name, state: fields.state };
  });
}

function answerResults(results: unknown): unknown[] {
  if (!Array.isArray(results)) return [];
  return results.map((result) => {
    const fields = record(result);
    return fields && { callId: fields.id, state: fields.state };
  });
}

/** The calls of a whole answer, among its entries. */
export function transcriptCalls(answer: Answer): readonly ProviderToolCall[] {
  return joinedTranscriptToolCalls([{ entryCount: answer.entries.length, tools: answerCalls(answer.tools) }]);
}

/**
 * The calls shown with `entries`, joined with those of an answer appended
 * after them: its calls follow those entries, and a call they hold that the
 * answer says ended (`tool_results`), or records again, takes its new state.
 */
export function appendedCalls(
  entries: readonly ConversationEntry[],
  calls: readonly ProviderToolCall[],
  answer: Answer,
): readonly ProviderToolCall[] {
  return joinedTranscriptToolCalls([
    { entryCount: entries.length, tools: calls },
    { entryCount: answer.entries.length, tools: answerCalls(answer.tools), results: answerResults(answer.tool_results) },
  ]);
}

/**
 * The calls that stay when the first `dropped` entries leave the chat, placed
 * among the rest. A call belongs to the entry before it, as the computer
 * fits its answers: it leaves with that entry.
 */
export function callsAfterDropping(calls: readonly ProviderToolCall[], dropped: number): readonly ProviderToolCall[] {
  if (dropped === 0) return calls;
  return calls.flatMap((call) =>
    call.afterEntries > dropped ? [{ ...call, afterEntries: call.afterEntries - dropped }] : [],
  );
}

/**
 * Where the turn a call can still run in starts: just past the person's
 * newest message while that turn is open, and past every entry once it
 * ended. A compaction is nobody's message and starts none.
 */
function runningTurnStart(entries: readonly ConversationEntry[], turnOpen: boolean): number {
  if (!turnOpen) return Number.POSITIVE_INFINITY;
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (entry?.role === "user" && !entry.summary) return index + 1;
  }
  return 0;
}

/**
 * The chat's lines in order: each shown entry (`row(entry)`, undefined for
 * one the chat leaves out) and, between them, each run of the calls made
 * there. A run goes on across an entry the chat leaves out. A call without a
 * result reads as running only in the newest turn, while it is open
 * (`turnOpen`, as the computer last observed it); otherwise it was cut off.
 */
export function placeCalls<Row>(
  entries: readonly ConversationEntry[],
  calls: readonly ProviderToolCall[],
  turnOpen: boolean,
  row: (entry: ConversationEntry) => Row | undefined,
): (Row | ToolRun)[] {
  const turn = runningTurnStart(entries, turnOpen);
  const lines: (Row | ToolRun)[] = [];
  let run: ToolRunCall[] = [];
  let next = 0;
  const take = (through: number) => {
    for (; next < calls.length && (calls[next] as ProviderToolCall).afterEntries <= through; next += 1) {
      const call = calls[next] as ProviderToolCall;
      run.push({ key: call.callId, name: call.name, state: shownToolCallState(call, turn) });
    }
  };
  const close = () => {
    if (run.length > 0) lines.push({ calls: run });
    run = [];
  };
  entries.forEach((entry, index) => {
    take(index);
    const shown = row(entry);
    if (shown === undefined) return;
    close();
    lines.push(shown);
  });
  take(entries.length);
  close();
  return lines;
}

/** `items` in order, with each run of consecutive calls among them (`callOf`) gathered into one. */
export function gatherToolRuns<Item>(
  items: readonly Item[],
  callOf: (item: Item) => ToolRunCall | undefined,
): (Item | ToolRun)[] {
  const lines: (Item | ToolRun)[] = [];
  let run: ToolRunCall[] = [];
  for (const item of items) {
    const call = callOf(item);
    if (call) {
      run.push(call);
      continue;
    }
    if (run.length > 0) lines.push({ calls: run });
    run = [];
    lines.push(item);
  }
  if (run.length > 0) lines.push({ calls: run });
  return lines;
}

export function isToolRun(line: unknown): line is ToolRun {
  return Array.isArray(record(line)?.calls);
}

/** One part of a run's line: what kind of work, and how many calls of it. */
export interface ToolRunPart {
  readonly category: ToolBurstCategory;
  readonly count: number;
}

/**
 * What a run's line says: the call running now (the newest that is), the
 * one call it holds, or how many calls of each kind; and how many failed.
 * The phone never receives a call's input, so each call counts on its own.
 */
type ToolRunLine =
  | { readonly kind: "call"; readonly label: string; readonly running: boolean; readonly failed: number }
  | { readonly kind: "summary"; readonly parts: readonly ToolRunPart[]; readonly failed: number };

export function toolRunLine(calls: readonly ToolRunCall[]): ToolRunLine {
  const { parts, failed } = summarizeToolBurst(calls);
  const running = [...calls].reverse().find((call) => call.state === "running");
  const only = calls.length === 1 ? calls[0] : undefined;
  const shown = running ?? only;
  if (shown) return { kind: "call", label: toolLabel(shown.name), running: running !== undefined, failed };
  return { kind: "summary", parts, failed };
}

/** The short name a call goes by: the desktop's verb for it, without its argument. */
export function toolLabel(name: string): string {
  return presentToolRow(name, null).label;
}

/** The label of a call's state. */
export function toolStateKey(state: string): string {
  switch (state) {
    case "running":
      return "chat.tools.state.running";
    case "completed":
      return "chat.tools.state.completed";
    case "failed":
      return "chat.tools.state.failed";
    case "canceled":
      return "chat.tools.state.canceled";
    default:
      return "chat.tools.state.unknown";
  }
}
