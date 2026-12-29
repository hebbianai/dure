/**
 * The chat of a chat-owned agent, as pure logic (#562).
 *
 * A chat-owned agent has no terminal: the computer's backend runs it, and the
 * phone reads its timeline and acts on it through the paired computer
 * (`AgentChatTimelineV1` and the three actions). Which way a message goes —
 * starting a turn, steering the running one, or waiting behind it — is the
 * computer's decision, the one its own composer makes, so the phone only says
 * what happened.
 *
 * Everything here is a function of its input so it can be tested without a
 * DOM or a computer; `agentChatView.ts` draws it.
 */

import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";
import { buildPendingQuestionAnswers } from "@/lib/agents/chat/agentPendingPresentation";
import {
  isTurnFailureCauseRow,
  saysTurnUnconfirmed,
  TURN_FAILURE_CAUSE_EVIDENCE_KIND,
  type TurnFailureCauseRow,
  turnFailureCause,
} from "@/lib/agents/chat/turnFailureCause";
import {
  parseTurnFailureReason,
  presentTurnFailure,
  type TurnFailurePresentation,
  type TurnFailureRecovery,
} from "@/lib/agents/chat/turnFailureReason";
import { DELIVERY_UNCONFIRMED_WORDS, isDeliveryUnconfirmedRow } from "@/lib/agents/chat/unconfirmedDelivery";
import { unconfirmedResends } from "@/lib/agents/chat/unconfirmedResend";
import { isWorkInputId } from "@/lib/agents/chat/workMessageDraft";
import { remoteQuote } from "@/lib/interactions/framedMessage";
import { summarizedPrompt } from "../../cli/lib/contracts/conversation-summary.mjs";
import { SILENT_CLOSES_BEFORE_UPDATE } from "./chat";
import { normalizePrompt } from "./chatQueue";
import { chatItemNotice } from "./agentChatItemNotice";
import type { ToolRunCall } from "./chatTools";
import { isCommandError } from "./commandError";
import type { AgentChatQuestion } from "./agentChatPendingWire";
import { withoutUnpushedLines } from "./cloudChanges";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatLatestFailure, AgentChatTimeline } from "./agentChatTimelineWire";
import type { AgentChatActionAnswer, AgentChatTimelineAnswer } from "./ipc";

/** How often an open chat asks again while the agent works or waits for an answer. */
export const AGENT_CHAT_ACTIVE_POLL_MS = 4_000;

/** How often an open chat asks again while the agent is idle. */
export const AGENT_CHAT_IDLE_POLL_MS = 12_000;

/** How many rows one read asks for. */
export const AGENT_CHAT_PAGE = 60;

/** Why the chat is not showing a fresh timeline, while it keeps asking. */
export type AgentChatWait = "unreachable" | "unavailable" | "agent_not_found" | "unknown";

/** Why the chat cannot be used with this computer until one side is updated. */
export type AgentChatFallback = "update_desktop" | "update_phone";

export type AgentChatStep =
  | { readonly kind: "show"; readonly timeline: AgentChatTimeline; readonly changed: boolean }
  | { readonly kind: "wait"; readonly wait: AgentChatWait }
  | { readonly kind: "fallback"; readonly fallback: AgentChatFallback };

function sequenceOf(item: AgentChatItem): number | undefined {
  return item.kind === "unknown" ? undefined : item.sequence;
}

function oldestSequence(items: readonly AgentChatItem[]): number | undefined {
  for (const item of items) {
    const sequence = sequenceOf(item);
    if (sequence !== undefined) return sequence;
  }
  return undefined;
}

/**
 * A row kept from an earlier answer. Only the newest page says which messages
 * the agent still holds, so a kept message no longer reads as held: it may
 * have been taken up since.
 */
function settled(item: AgentChatItem): AgentChatItem {
  return item.kind === "message" && item.held ? { ...item, held: false } : item;
}

/**
 * The newest page, with the older rows this chat already paged back to kept
 * in front of it, so a poll does not take away what the person scrolled up
 * to read.
 */
export function mergeNewest(
  previous: AgentChatTimeline | undefined,
  next: AgentChatTimeline,
): AgentChatTimeline {
  const start = oldestSequence(next.items);
  if (!previous || start === undefined || next.older == null) return next;
  const kept = previous.items
    .filter((item) => {
      const sequence = sequenceOf(item);
      return sequence !== undefined && sequence < start;
    })
    .map(settled);
  if (kept.length === 0) return next;
  return {
    ...next,
    items: [...kept, ...next.items],
    older: previous.older ?? null,
  };
}

/**
 * An item as the desktop's timeline readers read a row, for the rules the
 * chat shares with them: which message a summary stands in for
 * (`summarizedPrompt`), what a failed turn's provider reported
 * (`turnFailureCause`), and that a message's delivery could not be confirmed
 * (`isDeliveryUnconfirmedRow`), also once that message was deleted
 * (`saidUnconfirmedOfDeleted`). None for an item none of them reads.
 */
function timelineRow(item: AgentChatItem): TurnFailureCauseRow | undefined {
  const row = (prompt: string | null | undefined, body: AgentTimelineItemBodyV1): TurnFailureCauseRow => ({
    item: { clientMessageId: prompt ?? null, body },
  });
  switch (item.kind) {
    case "message":
      return row(item.client_message_id, {
        type: "message",
        role: item.role === "user" ? "user" : "assistant",
        markdown: item.text,
      });
    case "conversation_summary":
      return row(item.client_message_id, {
        type: "conversation_summary",
        markdown: item.text ?? "",
        ...(item.command == null ? {} : { command: item.command }),
      });
    case "error":
      return row(item.client_message_id, { type: "error", code: item.code ?? "", message: item.message });
    case "turn_failure_cause":
      return row(item.client_message_id, {
        type: "provider_evidence",
        namespace: "",
        kind: TURN_FAILURE_CAUSE_EVIDENCE_KIND,
        value: {
          error: item.error ?? null,
          status: item.status ?? null,
          requiredRuntimeVersion: item.required_runtime_version ?? null,
        },
      });
    case "message_deleted":
      return row(item.client_message_id, {
        type: "provider_evidence",
        namespace: "dure.delivery",
        kind: "deleted",
        value: { clientMessageId: item.client_message_id, ...(item.unconfirmed && { unconfirmed: true }) },
      });
    default:
      return undefined;
  }
}

/** The messages whose sender deleted them (#5097), by client message ID: a row
 * says so where the delete happened, and one right after the message itself
 * where the computer sends that without its words. It reads every page the
 * chat holds, so a message that was read with its words before reads as
 * deleted too. */
export function deletedMessages(items: readonly AgentChatItem[]): ReadonlySet<string> {
  return new Set(items.flatMap((item) => (item.kind === "message_deleted" ? [item.client_message_id] : [])));
}

/** A failed turn as the chat reads it: its status row, how it reads, and
 * the rows drawn with it rather than as rows of their own. */
interface FailedTurn {
  readonly sequence: number;
  /** The message that began it, by its client message ID. */
  readonly prompt: string | null;
  readonly presentation: TurnFailurePresentation;
  readonly folded: readonly AgentChatItem[];
}

/** The message whose delivery `item` says could not be confirmed (#4513), by
 * its client message ID; none for any other row. */
export function unconfirmedMessage(item: AgentChatItem): string | undefined {
  const row = timelineRow(item);
  return row && isDeliveryUnconfirmedRow(row) ? (row.item.clientMessageId ?? undefined) : undefined;
}

/** What to say of a delivery that could not be confirmed, as a locale key, for
 * the backend's own words. None for other words: those of a cloud's agent send
 * the person to that cloud, where this conversation would not show the message. */
export function unconfirmedKey(written: string): string | undefined {
  return written === DELIVERY_UNCONFIRMED_WORDS ? "ipc.agentConversation.deliveryUnconfirmed" : undefined;
}

/** Every message whose delivery could not be confirmed, by its client message
 * ID, with what the backend wrote about it. Not one that began a turn: that
 * turn's end says it (`failedTurns`). */
export function unconfirmedMessages(items: readonly AgentChatItem[]): ReadonlyMap<string, string> {
  const folded = foldedItems(items, items.map(timelineRow));
  return new Map(
    items.flatMap((item): [string, string][] => {
      const id = folded.has(item) ? undefined : unconfirmedMessage(item);
      return item.kind === "error" && id !== undefined ? [[id, item.message]] : [];
    }),
  );
}

/** The hub sends queue previews without IDs, and history completeness
 * instead of the boundary row. Neither can safely identify a hidden copy.
 * A cloud writes its own diagnostic, never the local delivery sentence. */
export function phoneResends(timeline: AgentChatTimeline, refusals: ReadonlyMap<string, number>) {
  const { items } = timeline;
  const { available } = unconfirmedResends(items.map(timelineRow).filter((row) => row !== undefined), {
    held: !timeline.history_complete || timeline.queued.length > 0,
    cloud: items.some((item) => item.kind === "cloud_changes" ||
      (item.kind === "error" && unconfirmedMessage(item) !== undefined && !unconfirmedKey(item.message))),
    queued: [],
    refusals,
  });
  for (const item of items) {
    if (item.kind !== "message" || !item.client_message_id) continue;
    const id = item.client_message_id;
    const again = available.get(id);
    if (!again) continue;
    const prompt = normalizePrompt(again.message);
    // The hub flattens several messages in a cut notice to one string
    // separated by blank lines under the fallback ID. It cannot name an
    // edited Work input either: send those from Work itself (talkDelivery).
    const notice = chatItemNotice(item.notice);
    if (item.notice != null && (notice?.kind !== "remote_message" || !remoteQuote(item.text)?.ends)) {
      available.delete(id);
      continue;
    }
    if (item.truncated || !prompt.ok || prompt.text !== again.message ||
        (id.endsWith("-queued") && item.text.includes("\n\n")) ||
        isWorkInputId(id)) available.delete(id);
  }
  return available;
}

/** The rows drawn with a failed turn rather than as rows of their own. */
function foldedItems(
  items: readonly AgentChatItem[],
  rows: readonly (TurnFailureCauseRow | undefined)[],
): ReadonlySet<AgentChatItem> {
  return new Set(failedTurns(items, rows).flatMap((failure) => failure.folded));
}

/** The error rows right before `index`. That a delivery could not be
 * confirmed is about a message, never a failure's words. */
function errorsBefore(items: readonly AgentChatItem[], index: number) {
  let start = index;
  while (start > 0 && items[start - 1]?.kind === "error") start -= 1;
  return items
    .slice(start, index)
    .flatMap((item) => (item.kind === "error" && unconfirmedMessage(item) === undefined ? [item] : []));
}

/**
 * Every failed turn the chat holds, drawn as the desktop draws one: Dure's
 * sentence, then the provider's words. One whose computer said why reads as
 * the desktop words that reason (`presentTurnFailure`), with what its
 * provider reported under the turn's prompt (`turnFailureCause`). One whose
 * computer did not say why, as an older computer, reads "Turn failed",
 * with the error rows right before it as its words: it names no prompt.
 * `rows` are `items` as `timelineRow` reads them.
 */
function failedTurns(
  items: readonly AgentChatItem[],
  rows: readonly (TurnFailureCauseRow | undefined)[],
): FailedTurn[] {
  const read = rows.filter((row) => row !== undefined);
  return items.flatMap((item, index): FailedTurn[] => {
    if (item.kind !== "status" || item.state !== "turn_failed") return [];
    const prompt = item.client_message_id ?? null;
    const reason = parseTurnFailureReason(item.reason);
    if (!reason) {
      const words = errorsBefore(items, index);
      const detail = words.map((error) => error.message).join("\n");
      const presentation: TurnFailurePresentation = { copy: "agentChat.status.turnFailed", detail: detail || null, recoveries: [] };
      return [{ sequence: item.sequence, prompt, presentation, folded: words }];
    }
    const presentation = presentTurnFailure(reason, turnFailureCause(read, prompt));
    const part = (other: number) => {
      const row = rows[other];
      return prompt !== null && row !== undefined && (isTurnFailureCauseRow(row, prompt) ||
        (presentation.unconfirmed === true && saysTurnUnconfirmed(row, prompt)));
    };
    return [{
      sequence: item.sequence,
      prompt,
      presentation,
      folded: items.filter((_, other) => part(other)),
    }];
  });
}

/**
 * `items` with only the skipped hooks that are true now: the newest row of
 * them, and none once that one counts no hook. A provider may say so while its
 * first turn runs, so the row stands before the message it came right after.
 */
function withCurrentSkippedHooks(items: readonly AgentChatItem[]): readonly AgentChatItem[] {
  const reports = items.flatMap((item) => (item.kind === "skipped_hooks" ? [item] : []));
  const newest = reports[reports.length - 1];
  if (!newest) return items;
  const others = items.filter((item) => item.kind !== "skipped_hooks");
  if (newest.count === 0) return others;
  let at = others.findIndex((item) => item.kind !== "unknown" && item.sequence > newest.sequence);
  if (at < 0) at = others.length;
  const opening = others[at - 1];
  if (opening?.kind === "message" && opening.role === "user") at -= 1;
  return [...others.slice(0, at), newest, ...others.slice(at)];
}

/**
 * The rows the chat draws, by the desktop's rules. A typed `/compact` is its
 * summary's row, not a message of its own (`summarizedPrompt`). What a failed
 * turn's provider reported is drawn with its failure (`failedTurns`), and so is
 * that nobody knows whether the agent has the turn's message. Of the
 * hooks a provider skips, only what is true now (`withCurrentSkippedHooks`).
 * That a message's delivery could not be confirmed is said under that message,
 * and is a row of its own only while the message is not among the rows, and
 * never of a message that was deleted since. That a message was deleted is
 * said in its place (`deletedMessages`), and is no row.
 * It reads every page the chat holds, so the rows of one rule may arrive in
 * different answers.
 */
export function shownItems(items: readonly AgentChatItem[]): readonly AgentChatItem[] {
  const rows = items.map(timelineRow);
  const stands = summarizedPrompt(rows.filter((row) => row !== undefined));
  const folded = foldedItems(items, rows);
  const shown = items.filter((item, index) => {
    const row = rows[index];
    return item.kind !== "message_deleted" && !folded.has(item) && !(row && stands(row.item));
  });
  const messages = new Set(shown.flatMap((item) => (item.kind === "message" ? (item.client_message_id ?? []) : [])));
  const deleted = deletedMessages(items);
  return withoutUnpushedLines(
    withCurrentSkippedHooks(shown.filter((item) => {
      const about = unconfirmedMessage(item) ?? "";
      return !messages.has(about) && !deleted.has(about);
    })),
  );
}

/** The statuses that end a turn without an answer. */
const UNANSWERED_TURN_ENDS: ReadonlySet<string> = new Set(["turn_failed", "turn_canceled"]);

/**
 * The answer the conversation's last turn ended on: the agent's last message
 * since that turn began, as the computer's backend reads a chat agent's final
 * response (`completed_turn` in `agent_conversation_outcome.rs`). The search
 * stops at the message or notice that opened the turn, and at a turn that
 * failed or was canceled, so a turn that only ran tools shows no earlier
 * one's words. One the agent opened itself, such as a goal's next turn, has
 * no row here that says where it began: if it only ran tools, the answer
 * before it still stands. None while a turn runs: its last message is not its
 * answer yet.
 */
export function finalAnswer({ items, turn }: Pick<AgentChatTimeline, "items" | "turn">): string | undefined {
  if (turn) return undefined;
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item.kind === "message") return item.role === "agent" ? item.text : undefined;
    if (item.kind === "status" && UNANSWERED_TURN_ENDS.has(item.state)) return undefined;
  }
  return undefined;
}

/** What the phone does about a failed turn, with what it needs to. */
export type AgentChatRecovery =
  | { readonly kind: "retry"; readonly text: string }
  | { readonly kind: "switch_account" };

/** A failed turn as the chat draws it, by the desktop's presentation. */
export interface AgentChatTurnFailure {
  /** Dure's sentence for the cause, an i18n key. */
  readonly copy: string;
  readonly detail: TurnFailurePresentation["detail"];
  /** A limit stopped the turn: another account goes on with it. */
  readonly atLimit?: true;
  /** Nobody knows whether the agent has the turn's message (#4817). */
  readonly unconfirmed?: true;
  /** What it says instead of `copy` while Dure goes on by itself (#4529). */
  readonly passing?: string;
  /** On the conversation's latest failure only, while no turn runs. */
  readonly recoveries: readonly AgentChatRecovery[];
}

/** What a failed turn the conversation stands at says, as an i18n key. One whose
 * message nobody confirmed asks the person to check the conversation. */
export function standingFailureCopy({ copy, unconfirmed }: Pick<AgentChatTurnFailure, "copy" | "unconfirmed">): string {
  return unconfirmed ? "ipc.agentConversation.deliveryUnconfirmed" : copy;
}

/** The recoveries the phone performs on the latest failure, by what each
 * needs of it. The others need the computer: signing in, the model picker,
 * its update. */
const PHONE_RECOVERIES: {
  readonly [Kind in TurnFailureRecovery]?: (failure?: AgentChatLatestFailure) => AgentChatRecovery | undefined;
} = {
  retry: (failure) => failure?.user_input?.trim() ? { kind: "retry", text: failure.user_input } : undefined,
  switch_account: () => ({ kind: "switch_account" }),
};

function phoneRecoveries(failure: TurnFailurePresentation, latest?: AgentChatLatestFailure) {
  return failure.recoveries.flatMap((kind) => PHONE_RECOVERIES[kind]?.(latest) ?? []);
}

/** Both a catalog observation and a loaded turn can offer another account. */
export function canSwitchAccount(failure?: AgentChatTurnFailure | TurnFailurePresentation): boolean {
  return failure?.recoveries.some((action) =>
    (typeof action === "string" ? action : action.kind) === "switch_account") ?? false;
}

/**
 * Each failed turn as the chat draws it, by its status row's sequence. Only
 * the conversation's latest failure offers what to do, while no turn runs, and
 * never for a message that may have reached the agent (`unconfirmedMessages`).
 */
export function turnFailures(timeline: AgentChatTimeline, listed?: TurnFailurePresentation): ReadonlyMap<number, AgentChatTurnFailure> {
  const standing = timeline.queued.length === 0 ? standingFailure(timeline) : undefined;
  const unconfirmed = unconfirmedMessages(timeline.items);
  return new Map(
    failedTurns(timeline.items, timeline.items.map(timelineRow)).map(({ sequence, prompt, presentation }) => {
      // Only the current failure can borrow a missing reason. Retrying still
      // requires the timeline's own cause and the original message.
      const fallback = listed && standing === sequence && presentation.copy === "agentChat.status.turnFailed";
      const active = fallback ? listed : presentation;
      const { copy, atLimit, unconfirmed: unknown, passing } = active;
      const { detail } = presentation;
      const offered = standing === sequence && !unconfirmed.has(prompt ?? "")
        ? phoneRecoveries(active, fallback ? undefined : timeline.latest_failure ?? undefined)
        : [];
      return [sequence, { copy, detail, ...(atLimit && { atLimit }), ...(unknown && { unconfirmed: unknown }), ...(passing && { passing }), recoveries: offered }];
    }),
  );
}

/** The row of the failure that still stands: the conversation did not go on
 * after it. An older computer names none; there it is the last failure with no
 * message after it. */
export function standingFailure(timeline: AgentChatTimeline): number | undefined {
  if (timeline.turn) return undefined;
  if (timeline.latest_failure) return timeline.latest_failure.sequence;
  const last = [...timeline.items].reverse().find((item) =>
    item.kind === "message" || (item.kind === "status" && item.state === "turn_failed"));
  return last?.kind === "status" ? last.sequence : undefined;
}

/** The conversation's latest turn, when it failed. */
export interface AgentChatLastFailure extends AgentChatTurnFailure {
  readonly sequence: number;
}

/**
 * The failure the conversation ended on, as the chat draws it, or nothing
 * when no turn failed, one runs since, or a message waits: the agent then
 * stopped on what holds that message. An older computer doesn't name the
 * failure: there it is the last row, if that is one, as a computer sends no
 * row for a turn that went well. One whose row the page lacks reads as a
 * failure nobody knows the reason of.
 */
export function lastTurnFailure(timeline: AgentChatTimeline, listed?: TurnFailurePresentation): AgentChatLastFailure | undefined {
  if (timeline.turn || timeline.queued.length > 0) return undefined;
  const last = [...timeline.items].reverse().find((item) => item.kind === "status" || item.kind === "message");
  const sequence =
    timeline.latest_failure?.sequence ??
    (last?.kind === "status" && last.state === "turn_failed" ? last.sequence : undefined);
  if (sequence === undefined) return undefined;
  const failure = turnFailures(timeline, listed).get(sequence);
  if (failure) return { sequence, ...failure };
  return listed
    ? { sequence, ...listed, recoveries: phoneRecoveries(listed) }
    : { sequence, copy: "agentChat.status.turnFailed", detail: null, recoveries: [] };
}

/** An older page put in front of what the chat shows. */
export function mergeOlder(current: AgentChatTimeline, page: AgentChatTimeline): AgentChatTimeline {
  const start = oldestSequence(current.items) ?? Number.POSITIVE_INFINITY;
  const older = page.items.filter((item) => {
    const sequence = sequenceOf(item);
    return sequence !== undefined && sequence < start;
  });
  return {
    ...current,
    items: [...older, ...current.items],
    older: page.older ?? null,
  };
}

const WAIT_REFUSALS: ReadonlySet<string> = new Set(["agent_not_found", "unavailable"]);

/** Fold one timeline answer into what the chat shows. */
export function applyTimelineAnswer(
  previous: AgentChatTimeline | undefined,
  answer: AgentChatTimelineAnswer,
): AgentChatStep {
  if (answer.outcome === "timeline" && answer.timeline) {
    const timeline = mergeNewest(previous, answer.timeline);
    const changed = !previous || JSON.stringify(previous) !== JSON.stringify(timeline);
    return { kind: "show", timeline, changed };
  }
  const code = answer.code ?? "unknown";
  return { kind: "wait", wait: WAIT_REFUSALS.has(code) ? (code as AgentChatWait) : "unknown" };
}

/**
 * A timeline request that failed before the computer answered. Silent closes
 * count as in the session chat (`SILENT_CLOSES_BEFORE_UPDATE`): one is as
 * likely a dropped relay as an older computer, but this chat has no terminal
 * to fall back to, so a run of them asks for the update outright.
 */
export function timelineFailure(
  error: unknown,
  silentCloses: number,
): { readonly step: AgentChatStep; readonly silentCloses: number } {
  const code = isCommandError(error) ? error.code : "";
  if (code === "conversation_no_answer") {
    const run = silentCloses + 1;
    return {
      silentCloses: run,
      step: run >= SILENT_CLOSES_BEFORE_UPDATE
        ? { kind: "fallback", fallback: "update_desktop" }
        : { kind: "wait", wait: "unreachable" },
    };
  }
  if (code === "agent_chat_desktop_outdated") {
    return { silentCloses: 0, step: { kind: "fallback", fallback: "update_desktop" } };
  }
  if (code === "conversation_version_unsupported") {
    return { silentCloses: 0, step: { kind: "fallback", fallback: "update_phone" } };
  }
  return { silentCloses: 0, step: { kind: "wait", wait: "unreachable" } };
}

/**
 * The agent is working on the running turn: it has taken up the turn's own
 * message. Until then the message reads as held and nothing claims a response.
 */
export function agentChatResponding(timeline: AgentChatTimeline): boolean {
  return !!timeline.turn && timeline.turn.held !== true;
}

/** The phone gets exits but not session_ready. Only an exit at the latest
 * timeline position is known not to have been superseded. */
export function agentChatProviderExited(timeline: AgentChatTimeline): boolean {
  const { items } = timeline;
  const newest = items[items.length - 1];
  // A message deleted after the exit adds a row behind it (#5097), which
  // says nothing of the session.
  let at = items.length - 1;
  while (items[at]?.kind === "message_deleted") at -= 1;
  const last = items[at];
  return !timeline.turn && last?.kind === "status" && last.state === "session_exited" &&
    (newest?.kind === "status" || newest?.kind === "message_deleted") && newest.sequence === timeline.latest;
}

/** The agent is busy or waiting for the person: ask more often. */
export function agentChatActive(timeline: AgentChatTimeline | undefined): boolean {
  return !!timeline && (!!timeline.turn || timeline.pending.length > 0 || timeline.queued.length > 0);
}

/**
 * How long until the chat asks again. Sooner while the agent is active,
 * unless the computer tells the chat each change as it happens (`watched`):
 * then asking is only the fallback, at the idle pace.
 */
export function pollDelay(
  timeline: AgentChatTimeline | undefined,
  watched: boolean,
  activeMs: number,
  idleMs: number,
): number {
  return agentChatActive(timeline) && !watched ? activeMs : idleMs;
}

/** What the composer and the cards say after an action, as an i18n key and its values. */
export interface AgentChatNotice {
  readonly key: string;
  readonly values?: Record<string, string>;
  /** A sent message's text goes back to the composer. */
  readonly giveBack: boolean;
}

const REFUSAL_TEXT: Record<string, string> = {
  agent_not_found: "agentChat.refused.agentNotFound",
  conversation_changed: "agentChat.refused.conversationChanged",
  invalid_request: "agentChat.refused.invalid",
  turn_changed: "agentChat.refused.turnChanged",
  not_running: "agentChat.refused.notRunning",
  request_not_found: "agentChat.refused.requestNotFound",
  runtime_unavailable: "agentChat.refused.runtimeUnavailable",
};

/** A refusal's reason, said in the phone's own words. One it does not know
 * yet is said by the computer's `detail`. */
const REASON_TEXT: ReadonlyMap<string, string> = new Map([
  ["answer_on_computer", "agentChat.refused.answerOnComputer"],
  ["phone_not_allowed", "answer.phoneNotAllowed"],
]);

/** What the screen says about one action's answer. `undefined`: nothing to say. */
export function actionNotice(
  kind: "send" | "interrupt" | "answer",
  answer: AgentChatActionAnswer,
): AgentChatNotice | undefined {
  if (answer.state === "done") {
    if (kind !== "send") return undefined;
    if (answer.delivery === "queued") return { key: "agentChat.sent.queued", giveBack: false };
    if (answer.delivery === "steered") return { key: "agentChat.sent.steered", giveBack: false };
    if (answer.delivery === "relaunching") return { key: "agentChat.sent.relaunching", giveBack: false };
    return undefined;
  }
  if (answer.state === "refused") {
    const reason = REASON_TEXT.get(answer.reason ?? "");
    if (reason) return { key: reason, giveBack: kind === "send" };
    const code = answer.code ?? "unknown";
    if (code === "rejected") {
      const detail = answer.detail?.trim();
      return detail
        ? { key: "agentChat.refused.rejected", values: { detail }, giveBack: kind === "send" }
        : { key: "agentChat.refused.rejectedPlain", giveBack: kind === "send" };
    }
    return { key: REFUSAL_TEXT[code] ?? "agentChat.refused.unavailable", giveBack: kind === "send" };
  }
  // It may have happened. A sent message goes back so it is not lost, with a
  // warning not to send it twice.
  return { key: "agentChat.uncertain", giveBack: kind === "send" };
}

/** A request that never reached the computer. */
export function actionError(kind: "send" | "interrupt" | "answer"): AgentChatNotice {
  return { key: "agentChat.notReached", giveBack: kind === "send" };
}

/** A tool row as one call of the run it is drawn in (`chatTools.ts`): by name and state only. */
export function toolRunCall(item: AgentChatItem): ToolRunCall | undefined {
  return item.kind === "tool" ? { key: String(item.sequence), name: item.name, state: item.state } : undefined;
}

/** The sentence of a status row. */
export function statusKey(state: string): string {
  switch (state) {
    case "turn_failed":
      return "agentChat.status.turnFailed";
    case "turn_canceled":
      return "agentChat.status.turnCanceled";
    case "session_failed":
      return "agentChat.status.sessionFailed";
    case "session_exited":
      return "agentChat.status.sessionExited";
    default:
      return "agentChat.status.unknown";
  }
}

/** A question as the shared pending-request presentation reads it. */
type PendingQuestionPresentation = Parameters<typeof buildPendingQuestionAnswers>[0][number];

function presentedQuestion(question: AgentChatQuestion): PendingQuestionPresentation {
  return {
    id: question.id,
    question: question.question,
    ...(question.header ? { header: question.header } : {}),
    options: question.options.map((option) => ({
      label: option.label,
      ...(option.description ? { description: option.description } : {}),
    })),
    multiSelect: question.multi_select,
    allowOther: question.allow_other,
    isSecret: question.is_secret,
  };
}

/**
 * The answers to a question card, built by the desktop card's own rule
 * (`buildPendingQuestionAnswers`): per question, the person's own words if
 * given, else the chosen labels in option order joined with ", ".
 * `undefined` while a question is unanswered.
 */
export function questionAnswers(
  questions: readonly AgentChatQuestion[],
  selections: readonly ReadonlySet<number>[],
  others: readonly string[],
): Record<string, string> | undefined {
  return buildPendingQuestionAnswers(questions.map(presentedQuestion), { ...selections }, { ...others });
}

/** Choose an option: a single-choice question keeps one, a multiple-choice one toggles. */
export function choose(
  selection: ReadonlySet<number> | undefined,
  option: number,
  multiSelect: boolean,
): ReadonlySet<number> {
  if (!multiSelect) return new Set([option]);
  const next = new Set(selection ?? []);
  if (next.has(option)) next.delete(option);
  else next.add(option);
  return next;
}
