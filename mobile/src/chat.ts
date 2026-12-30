/**
 * The chat view of one agent session, as pure logic (#361).
 *
 * The phone reads the agent's provider conversation through the paired
 * computer (`ConversationTranscriptV1`), or from a server it reaches over
 * SSH, and types into it through the Host's prompt admission
 * (`AgentPromptV1`): at an idle prompt, and during a turn where the computer
 * or the server's Host offers it ([`promptAdmission`]). It observes the
 * running agent; it never takes it over, and the terminal stays one tap
 * away.
 *
 * Everything here is a function of its input so it can be tested without a
 * DOM or a computer; `chatView.ts` draws it.
 */

import { isShutdownProvider } from "@/lib/agents/providerCatalog";
import { parseSessionUnfinished } from "@/lib/work/unfinishedCopy";
import type { ChatSummary } from "./chatSummaryRow";
import type { AgentApprovalChoice, AgentApprovalRequest } from "@/lib/agents/approvalRequest";
import type { PendingAnswerState } from "@/lib/agents/pendingAnswer";
import { isShownImageFile, splitPromptAttachments } from "@/lib/agents/attachmentPrompt";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import type { ProviderToolCall } from "@/lib/agents/chat/transcriptToolCalls";
import { hostTurnRuns } from "@/lib/agents/agentStateModel";
import { hostPromptTakesMessage } from "@/lib/agents/hostPromptAdmission";
import { hostWaitOf } from "@/lib/agents/inputReason";
import { agentInputWhileWorking } from "@/lib/agents/providerInputWhileWorking";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { presentImages } from "./chatImages";
import type { AgentReadiness, PromptAdmission } from "./chatQueue";
import { appendedCalls, callsAfterDropping, placeCalls, type ToolRun, transcriptCalls } from "./chatTools";
import { isCommandError } from "./commandError";
import type { ConversationEntry, ConversationImage, InboxWake } from "./conversationEntryWire";
import { t } from "./i18n";
import type { ConversationRefusal } from "./conversationRefusalWire";
import type {
  ConversationCursor,
  ConversationTranscriptAnswer,
  HubProbeSession,
} from "./ipc";
import type { AgentPromptAnswer } from "./agentPromptCommands";
import type { PromptPicture } from "./promptPictures";
import type { PromptAttachmentReference, WorkMessageReplyQuote } from "../../cli/lib/contracts/prompt-attachments.mjs";
import type { RemoteSession } from "./sessions";
import { sessionRestingSince } from "./sessionRows";

export type SessionView = "chat" | "terminal";

/**
 * The view a session that reports a conversation opens on.
 *
 * Founder decision on #361: always Chat, whatever the agent is doing. One
 * constant, so changing the default is a one-line change.
 */
export const CONVERSATION_DEFAULT_VIEW: SessionView = "chat";

/** Sessions without a conversation (shells, remote hosts) have nothing to show in Chat. */
export function defaultSessionView(conversation: boolean): SessionView {
  return conversation ? CONVERSATION_DEFAULT_VIEW : "terminal";
}

/** The providers whose transcript a server reads for Chat. */
const SERVER_CHAT_PROVIDERS: ReadonlySet<string> = new Set(["claude", "codex"]);

/**
 * What a server session's Host must advertise for Chat (#384): its runtime
 * state (idle or working), the conversation the provider reported, and the
 * idle-only prompt.
 */
const SERVER_CHAT_CAPABILITIES = [
  "agent_runtime_state_v1",
  "provider_conversation_identity_v1",
  "agent_prompt_v1",
] as const;

/**
 * What a session on a server this phone reaches over SSH offers the chat
 * besides a prompt at an idle agent: one during a turn (#2007), where the
 * provider adapter declares its prompt takes typed input while it works and
 * the session's Host negotiates `agent_prompt_while_working_v1`. The phone
 * is that Host's client, so it reads the adapter table's projection itself,
 * as the desktop composer does for its own Hosts; a computer's catalog says
 * the same through `prompt_while_working` ([`hubChatOffers`]). The Host
 * still admits or refuses each prompt.
 */
export function serverChatOffers(session: Pick<RemoteSession, "provider_id" | "capabilities">): {
  readonly promptWhileWorking: boolean;
} {
  return {
    promptWhileWorking: agentInputWhileWorking(session.provider_id, session.capabilities) === "accepted",
  };
}

/**
 * What a computer's catalog row offers the chat besides a prompt at an idle
 * agent: one during a turn (`prompt_while_working`), and pictures with it
 * (`prompt_images`; `unavailable` lets a pasted picture say why it cannot go).
 */
export function hubChatOffers(
  session: Partial<Pick<HubProbeSession, "prompt_while_working" | "prompt_images">>,
): { readonly promptWhileWorking: boolean; readonly pictures: "offered" | "unavailable" } {
  return {
    promptWhileWorking: session.prompt_while_working === true,
    pictures: session.prompt_images === true ? "offered" : "unavailable",
  };
}

/**
 * A computer says which of its sessions it serves. A server is asked
 * directly when its Host can serve the agent (#384).
 *
 * Whether a session on a server this phone reaches over SSH opens on Chat: a
 * managed Claude Code or Codex agent whose Host can serve it. Whether the
 * server's own Dure CLI can read the transcript is learned by asking; one that
 * cannot gives way to the terminal (`update_server`).
 */
export function offersServerChat(session: RemoteSession): boolean {
  return (
    session.ready &&
    session.session_class === "managed" &&
    SERVER_CHAT_PROVIDERS.has(session.provider_id) &&
    SERVER_CHAT_CAPABILITIES.every((capability) => session.capabilities.includes(capability))
  );
}

/**
 * Whether a computer's row opens on a chat alone, with nothing to attach: a
 * chat-owned agent's (#562), an ended agent's whose computer reads its last
 * conversation (#844), or an ended unfinished agent whose quiet bar lets the
 * person dismiss or continue it (#4859).
 */
export function opensChatOnly(
  session: Pick<RemoteSession, "ready"> & Partial<Pick<HubProbeSession, "agent_chat" | "last_conversation" | "presentation">>,
): boolean {
  return (
    session.agent_chat === true ||
    (!session.ready &&
      (session.last_conversation === true ||
        parseSessionUnfinished(session.presentation?.unfinished) !== undefined))
  );
}

/**
 * Whether a chat-owned agent ended with nobody knowing how its last turn in a
 * cloud ended (#4607): its computer reads the conversation and takes no
 * message for it. One that rests ended too, for a phone that knows no more, and
 * a message wakes it only while the provider can still launch.
 */
export function chatForReading(session: Partial<Pick<HubProbeSession, "agent_chat" | "presentation">>): boolean {
  const shown = session.presentation;
  return session.agent_chat === true && shown?.displayState === "exited" &&
    shown.cloudTurnUnconfirmed === true && shown.restingSinceMs === undefined;
}

/** The backend offers Resume on one generation of a terminal agent. */
export function resumableAgentId(session: RemoteSession & Partial<HubProbeSession>): string | undefined {
  if (isShutdownProvider(session.provider_id) || !session.resume_session || !session.last_conversation || session.ready || session.agent_chat ||
      session.presentation?.restingSinceMs !== undefined) return undefined;
  const currentEpochFailure =
    session.failure != null &&
    session.failure.terminal_epoch === session.terminal_epoch;
  const unexpectedExit =
    currentEpochFailure && session.failure?.code === "provider_exited";
  const unfinished =
    !currentEpochFailure &&
    parseSessionUnfinished(session.presentation?.unfinished) !== undefined;
  if (!unexpectedExit && !unfinished) return undefined;
  return session.presentation?.agentId?.trim() || undefined;
}

/** A resting terminal has no prompt. Only its computer's agent ID can open
 * the person's conversation, whether or not it also serves a transcript. */
export function restingAgentId(session: RemoteSession & Partial<HubProbeSession>, personal?: boolean): string | undefined {
  if (!personal || session.ready || session.agent_chat || isShutdownProvider(session.provider_id) || sessionRestingSince(session) === undefined) return undefined;
  return session.presentation?.agentId?.trim() || undefined;
}

/** How often an open chat asks again while nothing else has told it to. */
export const CHAT_POLL_INTERVAL_MS = 15_000;

/** How many of the newest messages the chat asks for. */
export const CHAT_TRANSCRIPT_LIMIT = 100;

/** The card's buttons, least committal first, as the provider offers them:
 * "Always allow" only beside the rule it saves (`alwaysRule`), which the card
 * shows with it. */
export function approvalButtons(request: AgentApprovalRequest): AgentApprovalChoice[] {
  const order: AgentApprovalChoice[] = ["deny", "approve_always", "approve"];
  return order.filter((choice) =>
    choice === "approve_always"
      ? request.alwaysRule !== undefined && request.choices.length > 0
      : request.choices.includes(choice),
  );
}

/** One answer from this phone, for the approval it names. */
export interface ApprovalAnswer extends PendingAnswerState {
  /** Why it did not land, as a locale key. */
  readonly problem?: string;
}

/** Why an answer the computer did not write did not land, as a locale key. */
export function approvalAnswerProblem(answer: AgentPromptAnswer): string | undefined {
  if (answer.state === "written_to_pty") return undefined;
  if (answer.state === "unknown") return "chat.approval.unconfirmed";
  switch (answer.code) {
    case "attention_changed":
    case "identity_changed":
      return "chat.approval.changed";
    case "phone_not_allowed":
      return "answer.phoneNotAllowed";
    case "unsupported_runtime":
    case "remote_unsupported":
      return "chat.approval.unavailable";
    default:
      return "chat.approval.failed";
  }
}

/** What the agent is doing, for the composer and for delivering a queued prompt. */
export function agentReadiness(runtime: AgentRuntimeState | undefined): AgentReadiness {
  if (!runtime) return "unknown";
  if (runtime.lifecycle === "exited") return "exited";
  if (runtime.lifecycle === "starting") return "starting";
  // The Host admits a prompt with no attention raised and after a failed
  // turn, never over a question, an approval, a gate or a dialog.
  if (!hostPromptTakesMessage(runtime.attention, runtime.programStatus)) return "attention";
  // Work the ended turn left running is no turn: the prompt starts the next.
  return hostTurnRuns(runtime) ? "working" : "idle";
}

/**
 * What the chat says above its composer about what the agent raised: a turn
 * that ended on an error, which is still news though the composer sends
 * (`error`); unsent text in its terminal holding the messages sent to it,
 * which the person sends or clears there (`held_prompts`); a dialog open in
 * its terminal, which the person may have opened themselves (`dialog`);
 * Claude's one-time question whether to turn on Code Mode (`code_mode`); an
 * agent something in its terminal keeps from starting (`start_held`); or
 * something else it asks there, which holds the message on the phone
 * (`asking`).
 */
export type AttentionNotice =
  | { readonly kind: "asking" | "dialog" | "code_mode" | "start_held" | "error" | "limit" }
  | { readonly kind: "held_prompts"; readonly count: number };

export function attentionNotice(runtime: AgentRuntimeState | undefined): AttentionNotice | undefined {
  if (runtime?.lifecycle !== "running") return undefined;
  if (runtime.attention === "error") return { kind: stoppedAtLimit(runtime.turnFailure) ? "limit" : "error" };
  if (agentReadiness(runtime) !== "attention") return undefined;
  const wait = hostWaitOf(runtime);
  switch (wait?.reason) {
    case "held_prompts":
      return { kind: "held_prompts", count: wait.count };
    case "resume_choice":
    case "terminal_dialog":
      return { kind: "dialog" };
    case "first_run_prompt":
      return { kind: "code_mode" };
    case "start_held":
      return { kind: "start_held" };
    default:
      return { kind: "asking" };
  }
}

/**
 * When a prompt from the phone goes to the agent (#863), mirroring the Host's
 * admission: at an idle prompt or once the agent's turn ended with only
 * background work left running, as a new prompt; or during a turn when the
 * computer or the phone itself asks the Host to take it then (`whileWorking`:
 * the catalog's `prompt_while_working`, or [`serverChatOffers`] for a
 * server) and the program itself reports it works — the Host
 * admits nothing else during a turn, so a dialog the program has open never
 * takes the text.
 *
 * One such prompt at a time: while one the phone sent is not in the
 * transcript yet (`unseen`), the next waits for idle, held on the phone.
 */
export function promptAdmission(
  runtime: AgentRuntimeState | undefined,
  { whileWorking, unseen }: { readonly whileWorking: boolean; readonly unseen: boolean },
): PromptAdmission {
  const readiness = agentReadiness(runtime);
  if (readiness === "idle") return "idle";
  if (readiness !== "working" || !runtime) return "later";
  return whileWorking && !unseen && runtime.programStatus === "working" ? "while_working" : "later";
}

/**
 * The part of a runtime observation that should make the chat ask again.
 *
 * A completed turn is the issue's trigger; a turn starting is added because it
 * is when the prompt that started it shows; a turn that leaves work raises no
 * count, so the mark reads `hostTurnRuns`. All are cheap: the computer
 * answers `unchanged` from its cursor when nothing it reads moved. Progress
 * inside a turn does not count: where the computer can tell the chat that the
 * transcript grew, its watch asks then (`chatView.ts`).
 */
export function refreshMark(runtime: AgentRuntimeState | undefined): string | undefined {
  return runtime ? `${runtime.turnCompletedCount}|${hostTurnRuns(runtime)}` : undefined;
}

/** What the chat currently shows. */
export interface ChatTranscript {
  readonly entries: readonly ConversationEntry[];
  /** The tool calls between the entries, placed among them; absent when there are none. */
  readonly tools?: readonly ProviderToolCall[];
  readonly cursor?: ConversationCursor;
  /** The entries start at the beginning of the conversation. */
  readonly historyComplete: boolean;
  readonly provider?: string;
  readonly conversationId?: string;
}

/** Why the chat is not showing a fresh transcript, while it keeps asking. */
export type ChatWait =
  | "conversation_unknown"
  | "transcript_unavailable"
  | "probe_timeout"
  | "unavailable"
  | "session_not_found"
  | "unreachable"
  /** The computer keeps closing without answering, as an older Dure would. */
  | "no_answer"
  | "unknown";

/** Why the chat gives way to the terminal for this session. */
export type ChatFallback =
  /** This phone cannot read the computer's answer: update the app. */
  | "update_phone"
  /** The server's Dure CLI predates Chat: update it there. */
  | "update_server"
  /** The session has no conversation the computer can serve. */
  | "not_available";

export type TranscriptStep =
  | { readonly kind: "show"; readonly transcript: ChatTranscript; readonly changed: boolean }
  | { readonly kind: "wait"; readonly wait: ChatWait }
  | { readonly kind: "fallback"; readonly fallback: ChatFallback };

function sameEntries(
  left: readonly ConversationEntry[],
  right: readonly ConversationEntry[],
): boolean {
  if (left.length !== right.length) return false;
  return left.every(
    (entry, index) =>
      entry.role === right[index].role &&
      entry.text === right[index].text &&
      Boolean(entry.truncated) === Boolean(right[index].truncated) &&
      JSON.stringify(entry.images ?? []) === JSON.stringify(right[index].images ?? []) &&
      JSON.stringify(entry.summary ?? null) === JSON.stringify(right[index].summary ?? null) &&
      JSON.stringify(entry.origin ?? null) === JSON.stringify(right[index].origin ?? null),
  );
}

function sameCalls(left: readonly ProviderToolCall[] = [], right: readonly ProviderToolCall[] = []): boolean {
  return JSON.stringify(left) === JSON.stringify(right);
}

/** `calls` as a transcript holds them: none when there are none. */
function shownCalls(calls: readonly ProviderToolCall[]): readonly ProviderToolCall[] | undefined {
  return calls.length > 0 ? calls : undefined;
}

const WAIT_REFUSALS: ReadonlySet<ConversationRefusal> = new Set([
  "conversation_unknown",
  "transcript_unavailable",
  "probe_timeout",
  "unavailable",
  "session_not_found",
]);

/**
 * Fold one transcript answer into what the chat shows. What was appended
 * joins the messages and tool calls shown, keeping the newest
 * `CHAT_TRANSCRIPT_LIMIT` messages and the calls made after them.
 *
 * `changed` is false when the messages and calls are the ones already drawn
 * — an `unchanged` answer always, and a re-read that found nothing new — so
 * the view repaints nothing.
 */
export function applyTranscriptAnswer(
  previous: ChatTranscript | undefined,
  answer: ConversationTranscriptAnswer,
): TranscriptStep {
  switch (answer.outcome) {
    case "transcript": {
      const transcript: ChatTranscript = {
        entries: answer.entries,
        tools: shownCalls(transcriptCalls(answer)),
        historyComplete: answer.history_complete,
        ...(answer.cursor ? { cursor: answer.cursor } : {}),
        ...(answer.provider ? { provider: answer.provider } : {}),
        ...(answer.conversation_id ? { conversationId: answer.conversation_id } : {}),
      };
      const changed =
        !previous ||
        previous.conversationId !== transcript.conversationId ||
        previous.historyComplete !== transcript.historyComplete ||
        !sameEntries(previous.entries, transcript.entries) ||
        !sameCalls(previous.tools, transcript.tools);
      return { kind: "show", transcript, changed };
    }
    case "appended": {
      // Only an answer to the cursor of what is shown: without it there is
      // nothing to join, and the next ask reads whole.
      if (!previous) return { kind: "wait", wait: "unknown" };
      const joined = [...previous.entries, ...answer.entries];
      const entries = joined.slice(-CHAT_TRANSCRIPT_LIMIT);
      const calls = callsAfterDropping(
        appendedCalls(previous.entries, previous.tools ?? [], answer),
        joined.length - entries.length,
      );
      return {
        kind: "show",
        transcript: {
          ...previous,
          entries,
          tools: shownCalls(calls),
          historyComplete: previous.historyComplete && entries.length === joined.length,
          ...(answer.cursor ? { cursor: answer.cursor } : {}),
        },
        changed: answer.entries.length > 0 || !sameCalls(previous.tools, calls),
      };
    }
    case "unchanged":
      return {
        kind: "show",
        transcript: {
          ...(previous ?? { entries: [], historyComplete: false }),
          ...(answer.cursor ? { cursor: answer.cursor } : {}),
        },
        changed: previous === undefined,
      };
    case "refused": {
      const code: ConversationRefusal = answer.code ?? "unknown";
      if (code === "remote_unsupported" || code === "unsupported_runtime") {
        return { kind: "fallback", fallback: "not_available" };
      }
      return { kind: "wait", wait: WAIT_REFUSALS.has(code) ? (code as ChatWait) : "unknown" };
    }
    default:
      return { kind: "wait", wait: "unknown" };
  }
}

/** The same read of the same transcript: where one ended is where the other did. */
function sameRead(left: ConversationCursor | undefined, right: ConversationCursor | undefined): boolean {
  if (left === undefined || right === undefined) return left === right;
  return (
    left.terminal_epoch === right.terminal_epoch &&
    left.conversation_id === right.conversation_id &&
    left.transcript?.offset === right.transcript?.offset &&
    left.transcript?.file === right.transcript?.file
  );
}

/**
 * An answer read on from the cursor `from` (#2006), onto what is shown. A
 * whole answer shows whatever was read before. One that continues a read
 * (`appended`, `unchanged`) shows only onto the read it continued: while a
 * server's stream of answers and the chat's own reads both move the cursor,
 * an answer to an older one would join its entries in the wrong place, so the
 * chat reads again instead (`read`).
 */
export function applyAnswerFrom(
  previous: ChatTranscript | undefined,
  answer: ConversationTranscriptAnswer,
  from: ConversationCursor | undefined,
): TranscriptStep | { readonly kind: "read" } {
  const continues = answer.outcome === "appended" || answer.outcome === "unchanged";
  if (continues && !sameRead(previous?.cursor, from)) return { kind: "read" };
  return applyTranscriptAnswer(previous, answer);
}

/**
 * Silent closes in a row before the chat suggests updating the computer.
 *
 * One silent close is as likely a dropped relay or a restarting desktop as an
 * older Dure — and an older Dure never offers the chat in the first place —
 * so a single one is just a failed ask.
 */
export const SILENT_CLOSES_BEFORE_UPDATE = 3;

/**
 * A transcript request that failed before the computer answered, and the run
 * of silent closes it extends or ends. It never forces the terminal: the chat
 * keeps asking, and says more only when the same thing keeps happening.
 */
export function transcriptFailure(
  error: unknown,
  silentCloses: number,
): { readonly step: TranscriptStep; readonly silentCloses: number } {
  const code = isCommandError(error) ? error.code : "";
  if (code === "conversation_no_answer") {
    const run = silentCloses + 1;
    return {
      silentCloses: run,
      step: { kind: "wait", wait: run >= SILENT_CLOSES_BEFORE_UPDATE ? "no_answer" : "unreachable" },
    };
  }
  if (code === "conversation_version_unsupported") {
    return { silentCloses: 0, step: { kind: "fallback", fallback: "update_phone" } };
  }
  if (code === "conversation_server_update_required") {
    return { silentCloses: 0, step: { kind: "fallback", fallback: "update_server" } };
  }
  return { silentCloses: 0, step: { kind: "wait", wait: "unreachable" } };
}

/** A prompt the computer wrote, shown until the transcript carries it. */
export interface SentPrompt {
  readonly text: string;
  /**
   * Matching user messages in the transcript when it was sent — only when the
   * transcript then was current (it had seen every completed turn), since a
   * stale one undercounts and would settle the bubble at the next read.
   */
  readonly matchesAtSend?: number;
  /** Completed turns the attached session reported when it was sent. */
  readonly turnsAtSend?: number;
  readonly conversationId?: string;
  /** Written during a turn: the agent takes it up at its next step. */
  readonly whileWorking?: true;
  /** The pictures it went with, shown in its bubble until a read shows it. */
  readonly pictures?: readonly PromptPicture[];
}

/** Whitespace is not what tells two prompts apart. */
function sameText(left: string, right: string): boolean {
  const squash = (text: string) => text.replace(/\s+/g, " ").trim();
  return squash(left) === squash(right);
}

/**
 * The person's messages with these words. A message's attachment lines are
 * not its words: a prompt sent with pictures comes back with a line naming
 * each (`splitPromptAttachments`).
 */
export function userMatches(transcript: ChatTranscript | undefined, text: string, title?: string): number {
  return (transcript?.entries ?? []).filter(
    (entry) => entry.role === "user" && ((title !== undefined && entry.text.startsWith(title) && sameText(entry.text.slice(title.length), text)) ||
      sameText(splitPromptAttachments(entry.text).body, text)),
  ).length;
}

/** Completed turns, from the runtime's decimal string. */
export function completedTurns(runtime: AgentRuntimeState | undefined): number | undefined {
  if (!runtime) return undefined;
  const turns = Number(runtime.turnCompletedCount);
  return Number.isSafeInteger(turns) ? turns : undefined;
}

/**
 * Remember a prompt the computer just wrote.
 *
 * `turns` is the attached session's count at that moment, not the last
 * transcript's: the transcript is usually a turn or more behind by the time a
 * queued prompt goes out, and comparing against it would settle at once.
 * `admission` is how it went (`deliveryDue`).
 */
export function sentPrompt(
  text: string,
  transcript: ChatTranscript | undefined,
  turns: number | undefined,
  admission: PromptAdmission = "idle",
  pictures?: readonly PromptPicture[],
): SentPrompt {
  const current = transcript?.cursor !== undefined && turns !== undefined &&
    transcript.cursor.turn_completed_count === turns;
  return {
    text,
    ...(current ? { matchesAtSend: userMatches(transcript, text) } : {}),
    ...(turns !== undefined ? { turnsAtSend: turns } : {}),
    ...(transcript?.conversationId ? { conversationId: transcript.conversationId } : {}),
    ...(admission === "while_working" ? { whileWorking: true as const } : {}),
    ...(pictures && pictures.length > 0 ? { pictures } : {}),
  };
}

/**
 * The transcript now carries the sent prompt, or no longer could: one more
 * user message with its text (where the count at send time is known), the
 * prompt's own turn completed, or another conversation.
 */
export function sentPromptSettled(sent: SentPrompt, transcript: ChatTranscript): boolean {
  if (sent.conversationId && transcript.conversationId &&
    transcript.conversationId !== sent.conversationId) {
    return true;
  }
  if (sent.matchesAtSend !== undefined && userMatches(transcript, sent.text) > sent.matchesAtSend) {
    return true;
  }
  const turns = transcript.cursor?.turn_completed_count;
  return sent.turnsAtSend !== undefined && turns !== undefined && turns > sent.turnsAtSend;
}

/** One message as the chat lists it. */
export interface ChatRow {
  /** A compaction, drawn as its folded row (`chatSummaryRow.ts`) instead of the rest. */
  readonly summary?: ChatSummary;
  /** Dure's inbox wake, drawn as its row (`chatInboxWakeRow.ts`) instead of the prompt. */
  readonly inboxWake?: InboxWake;
  /** The original quoted above a person's Work reply, separate from the new text. */
  readonly replyTo?: WorkMessageReplyQuote;
  readonly role: "user" | "agent";
  readonly text: string;
  readonly truncated: boolean;
  /** The images the person attached, which stand where their tokens were. */
  readonly images: readonly ConversationImage[];
  /** The files the person attached: on the computer, or pictures from a phone. */
  readonly files: readonly ChatFile[];
}

/** A file a person's message names: where the computer saved it, and its own name. */
export interface ChatFile {
  readonly path: string;
  readonly name: string;
  /**
   * What the screen calls it, as its chip, its thumbnail and the viewer:
   * its own name, or for a pasted picture, whose name the person never
   * chose, its place among the message's pictures.
   */
  readonly label: string;
  /** The picture of it the computer shows when asked, where its answer named one (#1749). */
  readonly picture?: ConversationImage;
}

/** A picture whose name the person never chose: what a paste is called. */
const PASTED_PICTURE = /^image\.(?:png|jpe?g|gif|webp)$/i;

/**
 * The computer numbers a message's files as they were attached
 * (`<number>-<name>`) and writes the pictures' lines first; the number is not
 * part of their name, so it never reaches the screen. A file sent in Work
 * (`received`) keeps the name it was sent by. A file the computer names as a
 * picture (`named`, by its line's place) carries it.
 */
export function attachedFiles(
  attachments: readonly PromptAttachmentReference[],
  named: readonly Pick<ConversationImage, "record" | "index">[] = [],
): ChatFile[] {
  // The computer's numbers: each file has its own, and they count the message's files.
  const numbers = attachments.map(({ fileName, received }) => (received ? undefined : /^(?:0|[1-9]\d*)-/.exec(fileName)?.[0]));
  const numbered =
    new Set(numbers).size === attachments.length &&
    numbers.every((number) => number !== undefined && Number.parseInt(number, 10) < attachments.length);
  let pictures = 0;
  return attachments.map(({ path, fileName }, index) => {
    const name = numbered ? fileName.slice(numbers[index]?.length) : fileName;
    if (isShownImageFile(name)) pictures += 1;
    const label = isShownImageFile(name) && PASTED_PICTURE.test(name) ? t("chat.pictures.picture", { n: pictures }) : name;
    const record = named.find((picture) => picture.index === index)?.record;
    return {
      path,
      name,
      label,
      ...(record === undefined ? {} : { picture: { record, index, attached: true, label } }),
    };
  });
}

/**
 * Where the computer saved a sent prompt's pictures, read from the message
 * that settled it. Only when that message can be told for sure: the
 * conversation shows exactly one more of the person's messages with these
 * words than when it was sent (`matchesAtSend`), the newest of them, with as
 * many attached files as it had pictures. A prompt settled by its turn or by
 * another conversation names no message.
 */
export function sentPicturePaths(sent: SentPrompt, transcript: ChatTranscript): readonly string[] | undefined {
  const count = sent.pictures?.length ?? 0;
  if (count === 0 || sent.matchesAtSend === undefined) return undefined;
  const matches = transcript.entries.flatMap((entry) => {
    if (entry.role !== "user") return [];
    const { body, attachments } = splitPromptAttachments(entry.text);
    return sameText(body, sent.text) ? [attachments] : [];
  });
  const newest = matches[matches.length - 1];
  if (matches.length !== sent.matchesAtSend + 1 || newest?.length !== count) return undefined;
  return newest.map(({ path }) => path);
}

/** One line of the chat's log: a message, or a run of the tool calls made between two. */
export type ChatLine = ChatRow | ToolRun;

/**
 * The chat's lines. Entries become rows one for one; empty messages are left
 * out. A compaction is a row whatever its text, which is then the command the
 * person typed for it (`ConversationEntry::summary`). Dure's inbox wake is its
 * row, never the person's message (`ConversationEntry::origin`); a computer
 * that sends no origin, or one of a kind this phone doesn't know, leaves the
 * message as it was. A person's message shows the images it names in place of
 * their `[Image #N]` tokens (`presentImages`), and lists the files a composer
 * attached by path, whose reference lines leave its text
 * (`splitPromptAttachments`, the computer's own rule). A file the computer
 * names as a picture it shows carries it; any other shows by name. Between
 * the rows, each run of the tool calls made there is one line (`placeCalls`).
 */
export function chatLines({ entries, tools = [] }: Pick<ChatTranscript, "entries" | "tools">): ChatLine[] {
  return placeCalls(entries, tools, chatRow);
}

function chatRow(entry: ConversationEntry): ChatRow | undefined {
  const truncated = entry.truncated === true;
  if (entry.summary) {
    const command = entry.text.trim() === "" ? null : entry.text;
    return { summary: { ...entry.summary, command }, role: "user", text: entry.text, truncated, images: [], files: [] };
  }
  if (entry.origin?.kind === "inbox_wake") {
    return { inboxWake: entry.origin, role: "user", text: entry.text, truncated, images: [], files: [] };
  }
  if (entry.role !== "user") {
    return entry.text.trim() === "" ? undefined : { role: "agent", text: entry.text, truncated, images: [], files: [] };
  }
  const { body, attachments, replyTo } = splitPromptAttachments(entry.text);
  const { text, images } = presentImages(body, entry.images);
  const files = attachedFiles(attachments, entry.attachments);
  return text.trim() !== "" || images.length > 0 || files.length > 0
    ? { role: "user", text, truncated, images, files, replyTo }
    : undefined;
}

/** A send now goes straight to the agent rather than into the queue. */
export function sendsNow(admission: PromptAdmission, queued: boolean): boolean {
  return admission !== "later" && !queued;
}

/**
 * A message sent now would wait on the phone until the agent is free: the
 * chat would hold it (`admission` is `later`) while the agent works, asks
 * something in its terminal or is still starting. The composer says so only
 * while this holds (#1749). A held message to an agent that exited or one the
 * phone has heard nothing from waits for no "free", so it gives no line.
 */
export function sendWaits(runtime: AgentRuntimeState | undefined, admission: PromptAdmission): boolean {
  if (admission !== "later") return false;
  const readiness = agentReadiness(runtime);
  return readiness === "working" || readiness === "attention" || readiness === "starting";
}
