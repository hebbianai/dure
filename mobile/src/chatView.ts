/**
 * The Chat tab of a session (#361): the agent's conversation as messages, and
 * a composer that is always enabled.
 *
 * # Why a controller rather than a render function
 *
 * The app redraws a screen by replacing its whole tree. A chat drawn that way
 * would lose the person's draft, their place in the history and the queued
 * prompt's in-flight state on every census or toast. So, like the terminal's
 * transcript node, one chat node lives as long as the attachment and is
 * re-mounted into each new tree; what changes is painted onto it in place.
 *
 * # What it asks and when
 *
 * The transcript is asked for when the chat is shown, when the attached
 * session's runtime reports a turn starting or ending, on pull-to-refresh and
 * on a slow interval while the chat is visible. Each ask echoes the previous
 * cursor, so the computer answers `unchanged` cheaply when nothing moved.
 *
 * While the chat is shown, a computer's watch tells it
 * each time the transcript grows, or a server hands it each answer on one
 * stream (`chatSchedule.ts`): what was appended shows as the agent writes.
 *
 * A queued prompt (see `chatQueue.ts`) is delivered whenever the runtime
 * reports the agent idle with no attention, or working where the computer
 * takes a prompt during a turn (`promptAdmission`) — whichever tab is showing.
 *
 * # Who settles a delivery
 *
 * Leaving a session and coming back makes a new controller while the old one
 * may still be waiting for the computer's answer. A delivery in flight is
 * therefore held per session in [`flights`], outside any controller: a new
 * controller for that session adopts it, shows it as sending and settles it,
 * and the old one leaves storage alone. A `sending` mark in storage with no
 * flight here can only be a delivery a closed app never heard back from.
 */

import "./chatView.css";
import { createAgentLoadRow, type LoadOptions } from "./agentLoadRow";
import { type TerminalDraft, terminalReceipts, waitingRow } from "./handoverMessages";
import { pendingApproval } from "@/lib/agents/approvalRequest";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";
import { PROVIDER_TASK_STATUS } from "@/lib/agents/providerTaskStatus";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { approvalUnshownLine } from "./approvalUnshown";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import { type BackgroundWorkAnswer, backgroundWorkView } from "./backgroundWork";
import type { RemoteSession } from "./sessions";
import { type ChatAnswerOptions, createChatAnswers } from "./chatAnswers";
import { createQuestionCard } from "./chatQuestionCard";
import { type Clock, computerClock, turnClock } from "./computerClock";
import {
  agentReadiness,
  attentionNotice,
  approvalButtons,
  CHAT_POLL_INTERVAL_MS,
  type ChatFallback,
  type ChatTranscript,
  type ChatWait,
  completedTurns,
  promptAdmission,
  applyAnswerFrom,
  refreshMark,
  type SentPrompt,
  sendsNow,
  sendWaits,
  sentPrompt,
  sentPicturePaths,
  sentPromptSettled,
  type TranscriptStep,
  transcriptFailure,
} from "./chat";
import type { CopyText } from "./chatCodeBlock";
import { createChatFrame } from "./chatFrame";
import { chatStatusClock, compactionCaption, workingWords } from "./workingTurn";
import type { AskImage } from "./chatImages";
import {
  afterDelivery,
  type DeliveryResult,
  deliveryDue,
  editQueuedPrompt,
  enqueuePrompt,
  loadChatEntry,
  type PromptTarget,
  type QueuedPrompt,
  type Returned,
  returnedOf,
  returnToComposer,
  saveQueuedPrompt,
  saveReturnedDraft,
  settleDelivery,
} from "./chatQueue";
import { createTranscriptLog } from "./chatLogRow";
import { type ChatWatchSources, createChatSchedule } from "./chatSchedule";
import { messageRow, sentRow } from "./chatMessageRow";
import { attentionNoticeText, type ComposerNote, FALLBACK_TEXT, noteText, WAIT_TEXT } from "./chatCopy";
import { createComposerPictures, pictureStrip } from "./composerPictures";
import { agentDot, element, glyph, loader, withMessageLang } from "./dom";
import { t } from "./i18n";
import type { PromptPicture } from "./promptPictures";
import { createRequestPresses } from "./requestPress";
import { holdSentPictures } from "./sentPictures";
import type { ConversationCursor, ConversationTranscriptAnswer } from "./ipc";
import type { AgentPromptAnswer } from "./agentPromptCommands";

/** The provider the catalog names, before the transcript arrives. */
export function chatSession(session: RemoteSession): Pick<ChatViewOptions, "agentName" | "terminalEpoch"> {
  return { agentName: session.session_name?.trim(), terminalEpoch: session.terminal_epoch };
}

export interface ChatViewOptions extends ChatWatchSources, ChatAnswerOptions, LoadOptions {
  readonly agentName?: string;
  /** `chatQueue.queueKey` of this session. */
  readonly queueKey: string;
  /** The provider process the catalog named, until a transcript names one. */
  readonly terminalEpoch: string;
  readonly fetch: (after?: ConversationCursor) => Promise<ConversationTranscriptAnswer>;
  readonly send: (
    text: string,
    target: PromptTarget,
    pictures: readonly PromptPicture[],
    keepDuringHandover?: boolean,
  ) => Promise<AgentPromptAnswer>;
  /**
   * Pictures with a prompt (#1749): `offered` where the computer takes them
   * for this session (the catalog entry's `prompt_images`); `unavailable`
   * where it does not, so a picture pasted into the field says so. Absent
   * where no computer is asked (a server's session): no pictures at all.
   */
  readonly pictures?: "offered" | "unavailable";
  /** What a code block's copy button calls. */
  readonly copyText: CopyText;
  /**
   * The computer asks the session's Host to take a prompt during a turn too
   * (the catalog entry's `prompt_while_working`). Without it a prompt sent
   * while the agent works waits on the phone until it is idle.
   */
  readonly promptWhileWorking?: boolean;
  /** The one-tap way to the Terminal tab. */
  readonly openTerminal: () => void;
  /** The chat cannot serve this session; the caller switches to Terminal and says why. */
  readonly fallBack: (fallback: ChatFallback) => void;
  readonly storage?: Pick<Storage, "getItem" | "setItem" | "removeItem">;
  readonly now?: () => number;
  readonly pollIntervalMs?: number;
  /**
   * Ask the computer for the agent's running background work. Given only when
   * the catalog entry carries `background_work`; without it there is no line.
   */
  readonly backgroundWork?: () => Promise<BackgroundWorkAnswer>;
  /**
   * Read one image a message names. A computer or a server names images
   * only where it answers this, so one that predates it is never asked.
   */
  readonly readImage?: AskImage;
}

export interface ChatController {
  searching(): boolean;
  draft(): TerminalDraft | undefined;
  restore(draft: TerminalDraft): void;
  /** Put the chat into `container`. Its draft, messages and place are kept. */
  mount(container: HTMLElement): void;
  /** The attached session's runtime state, each time it changes. */
  observe(runtime: AgentRuntimeState | undefined): void;
  /** Shown or hidden by the Chat / Terminal switch. Polls only while shown. */
  setVisible(visible: boolean): void;
  dispose(): void;
}

/** One delivery on its way to the computer. */
interface Flight {
  readonly prompt: QueuedPrompt;
  /** What the bubble waits for once the computer has written it. */
  readonly sent: SentPrompt;
  readonly result: Promise<DeliveryResult>;
  /** The controller that settles it: the one that started it, or one that adopted it. */
  owner: object;
}

/**
 * Deliveries in flight, by `queueKey`, for as long as this app runs.
 *
 * Module state on purpose: it is the one fact that must outlive the
 * controller that started it. See "Who settles a delivery" above.
 */
const flights = new Map<string, Flight>();

export function createChatView(options: ChatViewOptions): ChatController {
  const now = options.now ?? (() => Date.now());
  const pollMs = options.pollIntervalMs ?? CHAT_POLL_INTERVAL_MS;
  const key = options.queueKey;
  const self = {};
  const held = terminalReceipts();
  const load = createAgentLoadRow(options, true, () => { paint(); deliver(); }, () => void refresh());

  let transcript: ChatTranscript | undefined;
  let wait: ChatWait | undefined;
  let silentCloses = 0;
  let fallback: ChatFallback | undefined;
  let queued: QueuedPrompt | undefined;
  let sent: SentPrompt | undefined;
  let note: ComposerNote | undefined;
  /** Text given back to the composer stays stored, with why, until sent or cleared. */
  let returned: Returned | undefined;
  let runtime: AgentRuntimeState | undefined;
  let lastMark: string | undefined;
  let delivering = false;
  let fetching = false;
  let again: { force: boolean } | undefined;
  let visible = false;
  let disposed = false;
  let whileWorkingWithdrawn = false;
  let retryTimer: ReturnType<typeof setTimeout> | undefined;
  /**
   * The retry floor came due after a "not now". It stays due until a delivery
   * starts, so a floor that fires while the agent cannot take the prompt (an
   * approval it raised meanwhile) is not lost: the next moment it can, it
   * tries once.
   */
  let retryDue = false;

  const older = element("p", "chat__older", t("chat.older"));
  const attention = element("div", "chat__attention");
  const attentionText = element("span", "chat__attention-text");
  const openTerminal = element("button", "chat__attention-action", t("chat.openTerminal"));
  openTerminal.type = "button";
  openTerminal.addEventListener("click", () => options.openTerminal());
  attention.append(attentionText, openTerminal);

  // The approval the agent waits on, answered here: what it asks, and the
  // answers its provider offers. The terminal stays one tap away.
  const answers = createChatAnswers(options, () => target().terminalEpoch, () => paint());
  const approval = element("section", "chat__approval");
  approval.setAttribute("aria-live", "polite");
  const approvalTitle = element("h3", "chat__approval-title");
  const approvalSummary = element("pre", "chat__approval-summary");
  // Why the agent asks, as its terminal says under the request.
  const approvalReason = element("p", "chat__approval-reason");
  const approvalProblem = element("p", "chat__approval-problem");
  approvalProblem.setAttribute("role", "alert");
  const approvalElsewhere = element("p", "chat__approval-elsewhere", t("chat.approval.inTerminal"));
  // What "Always allow" saves, said with the answers.
  const approvalAlways = element("p", "chat__approval-always");
  const approvalActions = element("div", "chat__approval-actions");
  const approvalTerminal = element("button", "chat__approval-terminal", t("chat.openTerminal"));
  approvalTerminal.type = "button";
  approvalTerminal.addEventListener("click", () => options.openTerminal());
  const approvalPresses = createRequestPresses();
  /** The approval the card shows (`answers.key`). */
  let approvalDrawn: string | undefined;
  approval.append(
    approvalTitle,
    approvalSummary,
    approvalReason,
    approvalProblem,
    approvalElsewhere,
    approvalAlways,
    approvalActions,
  );
  approval.hidden = true;
  const question = createQuestionCard(() => options.openTerminal());

  // The agent's subagents, workflows, shells and monitors: one line,
  // collapsed, over what runs and what ended beside it. Its chevron says it
  // folds, as the desktop's fold does, and stands on the rows' mark column.
  const background = element("details", "chat__background");
  background.hidden = true;
  background.setAttribute("aria-label", t("chat.backgroundWork.label"));
  const backgroundSummary = element("summary", "chat__background-summary");
  const backgroundSummaryText = element("span", "chat__background-summary-text");
  backgroundSummary.append(glyph(iconChevronRight, 12, "chat__background-chevron"), backgroundSummaryText);
  const backgroundRows = element("ul", "chat__background-rows");
  background.append(backgroundSummary, backgroundRows);
  // The pictures in the composer, where pictures can go at all.
  const pictures = options.pictures
    ? createComposerPictures({
        offered: options.pictures === "offered",
        changed: () => composerChanged(),
        refused: (problem) => {
          note = { kind: "picture", problem };
          paintComposer();
        },
      })
    : undefined;
  const frame = createChatFrame({
    top: older,
    aboveComposer: [approval, question.node, attention, background, load.node],
    ...(pictures ? { composerTray: pictures.tray } : {}),
    ...(pictures?.attach ? { composerLeading: [pictures.attach] } : {}),
    refresh: () => void refresh(true),
  });
  const { list, outgoing, status, note: composerNote, input, send, followEnd, fitInput } = frame;
  pictures?.listen(input);
  /** What the composer holds besides its text. */
  const attached = (): readonly PromptPicture[] => pictures?.pictures ?? [];
  // The hub holds text only. Keep pictures in the composer for the new session.
  const composerReady = () => (input.value.trim() !== "" || attached().length > 0) && !pictures?.preparing &&
    (!load.moving() || (load.active() && !attached().length));
  // Opening the rows takes room from the conversation; one that follows its
  // end keeps its latest line in view.
  background.addEventListener("toggle", () => followEnd());
  input.placeholder = t("chat.composer.placeholder");

  const readiness = () => agentReadiness(runtime);
  const admission = () => {
    if (load.moving()) return load.active() && !queued?.pictures?.length ? "while_working" : "later";
    return promptAdmission(runtime, {
      whileWorking: options.promptWhileWorking === true && !whileWorkingWithdrawn,
      unseen: sent !== undefined,
    });
  };

  const target = (): PromptTarget => {
    const conversationId = transcript?.conversationId ?? transcript?.cursor?.conversation_id;
    return {
      terminalEpoch: transcript?.cursor?.terminal_epoch ?? options.terminalEpoch,
      ...(conversationId ? { conversationId } : {}),
    };
  };

  const persist = () => saveQueuedPrompt(options.storage, key, queued, delivering);

  /** Keep what the composer holds as given back, with why. */
  const saveReturned = () => {
    if (returned) saveReturnedDraft(options.storage, key, input.value, returned.reason, attached(), returned.retryAtMs);
  };

  /** Given-back words and pictures stay given back as they are edited; emptied, they are forgotten. */
  const composerChanged = () => {
    saveReturned();
    if (input.value.trim() === "" && attached().length === 0) {
      returned = undefined;
      if (note?.kind === "returned") note = undefined;
    }
    paintComposer();
  };

  /** Put text and pictures back in the composer, in front of the draft, and keep them stored. */
  const giveBack = (text: string, why: Returned, given: readonly PromptPicture[] = []) => {
    input.value = returnToComposer(text, input.value);
    returned = returnedOf(why);
    pictures?.putBack(given);
    note = { kind: "returned", ...returned };
    saveReturned();
  };

  const log = createTranscriptLog(frame, older, options);
  const paintRows = () => log.show(transcript);

  // Runtime records arrive often while an agent works; repainting a bubble
  // nobody changed would take the Edit or Cancel being pressed out from under
  // the finger.
  let outgoingDrawn: string | undefined;
  let statusDrawn: string | undefined;

  /** The prompt held on the phone, with its state and a way to change it. */
  const queuedRow = (prompt: QueuedPrompt): HTMLElement => {
    const row = messageRow("user", prompt.text, false, options.copyText, pictureStrip(prompt.pictures));
    row.classList.add("chat__row--queued");
    const meta = element("div", "chat__meta");
    if (delivering) {
      meta.append(loader(12), element("span", undefined, t("chat.queue.sending")));
    } else {
      // One line says where it is and when it goes; a second only while the
      // computer cannot be reached.
      const lines = element("div", "chat__meta-text");
      lines.append(element("span", undefined, t(runtime?.compactingSinceMs !== undefined ? "chat.queue.compacting" : "chat.queue.queued")));
      if (prompt.wait === "unreachable" || prompt.wait === "probe_timeout") {
        lines.append(element("span", "chat__meta-hint", t("chat.queue.retrying")));
      }
      const edit = element("button", "chat__meta-link", t("chat.queue.edit"));
      edit.type = "button";
      edit.addEventListener("click", () => {
        if (!queued || delivering) return;
        input.value = editQueuedPrompt(queued, input.value);
        pictures?.putBack(queued.pictures ?? []);
        queued = undefined;
        persist();
        paint();
        input.focus();
      });
      const cancel = element("button", "chat__meta-link", t("chat.queue.cancel"));
      cancel.type = "button";
      cancel.addEventListener("click", () => {
        if (!queued || delivering) return;
        queued = undefined;
        persist();
        paint();
      });
      // One group, so a caption with no room beside them moves both to the
      // next line together rather than leaving Cancel alone there.
      const links = element("div", "chat__meta-links");
      links.append(edit, cancel);
      meta.append(lines, links);
    }
    row.append(meta);
    return row;
  };

  // A prompt sent during a turn shows in the transcript only when the turn
  // ends, so it stays above one held behind it.
  const paintOutgoing = () => {
    const receipts = held.texts();
    const caption = load.waiting(receipts.length);
    const ids = (shown?: readonly PromptPicture[]) => shown?.map((picture) => picture.id);
    const drawn = JSON.stringify([
      receipts, caption, queued?.text, ids(queued?.pictures), queued?.wait, delivering,
      sent?.text, ids(sent?.pictures), sent?.whileWorking, runtime?.compactingSinceMs,
    ]);
    if (drawn === outgoingDrawn) return;
    outgoingDrawn = drawn;
    const compacting = runtime?.compactingSinceMs !== undefined ? compactionCaption(options.agentName) : undefined;
    outgoing.replaceChildren(
      ...(sent ? [sentRow(sent, options.copyText, compacting)] : []),
      ...receipts.map((text) => waitingRow(text, options.copyText, caption)),
      ...(queued ? [queuedRow(queued)] : []),
    );
  };

  const followStatus = chatStatusClock(status);
  const paintStatus = () => {
    const state = readiness();
    const empty = list.childElementCount === 0 && !queued && !sent && !held.texts().length;
    const drawn = JSON.stringify([fallback, wait, transcript === undefined, state, empty, runtime?.compactingSinceMs, load.moving()]);
    if (drawn === statusDrawn) return;
    statusDrawn = drawn;
    const parts: Node[] = [];
    let compacting = false;
    const say = (text: string) => parts.push(element("span", undefined, t(text)));
    if (fallback) {
      say(FALLBACK_TEXT[fallback]);
      const retry = element("button", "chat__meta-action", t("chat.retry"));
      retry.type = "button";
      retry.addEventListener("click", () => {
        fallback = undefined;
        paint();
        void refresh(true);
        if (visible) startPolling();
      });
      parts.push(retry);
    } else if (wait && !load.moving()) {
      say(WAIT_TEXT[wait]);
    } else if (!transcript) {
      parts.push(loader(12));
      say("chat.loading");
    } else if (runtime?.compactingSinceMs !== undefined) {
      compacting = true;
      parts.push(loader(12), workingWords({ compactingSinceMs: runtime.compactingSinceMs, turnClock: turnClock(now(), now) }));
    } else if (state === "working") {
      parts.push(loader(12));
      say("chat.status.working");
    } else if (state === "exited" && !load.moving()) {
      say("chat.status.exited");
    } else if (empty) {
      say("chat.empty");
    }
    status.replaceChildren(...parts);
    load.compactingShown(compacting);
    status.hidden = parts.length === 0;
    followStatus(visible && !disposed);
  };

  const shownApproval = () => {
    const pending = options.answerApproval ? pendingApproval(runtime) : undefined;
    return pendingRequestShown(pending, pending && answers.to(pending.attentionId)) ? pending : undefined;
  };

  const paintApproval = () => {
    const pending = shownApproval();
    approval.hidden = pending === undefined;
    const key = pending && answers.key(pending.attentionId);
    // An answer that appears, as "Always allow" once its rule settled, moves
    // the others, as does another reason above them: the card holds presses
    // again.
    const offered = pending ? approvalButtons(pending.request) : [];
    approvalPresses.place(
      key ? [key, ...offered, pending?.request.alwaysRule ?? "", pending?.request.reason ?? ""] : [],
    );
    // Another request is read from its first line.
    if (key !== approvalDrawn) approval.scrollTop = 0;
    approvalDrawn = key;
    approval.dataset.request = key ?? "";
    if (!pending) return;
    const answer = answers.to(pending.attentionId);
    approvalTitle.textContent = t("chat.approval.title", { tool: pending.request.toolName });
    const requestSummary = pending.request.summary ?? "";
    withMessageLang(approvalSummary, requestSummary).textContent = requestSummary;
    approvalSummary.hidden = !requestSummary;
    const reason = pending.request.reason ?? "";
    withMessageLang(approvalReason, reason).textContent = reason;
    approvalReason.hidden = !reason;
    approvalProblem.textContent = answer?.problem ? t(answer.problem) : "";
    approvalProblem.hidden = !answer?.problem;
    const choices = offered;
    approvalElsewhere.hidden = choices.length > 0;
    approvalTerminal.classList.toggle("chat__approval-action--primary", choices.length === 0);
    const buttons = choices.map((choice) => {
      const button = element(
        "button",
        `chat__approval-action${choice === "approve" ? " chat__approval-action--primary" : ""}`,
        t(`chat.approval.${choice}`),
      );
      button.type = "button";
      approvalPresses.wire(button, answers.key(pending.attentionId), () => answer?.state === "sending", () =>
        void answers.approve(pending, choice));
      return button;
    });
    // The rule "Always allow" saves stands with the answers, which then stand
    // in one column, the main one on top, as three do not fit a phone's row.
    const rule = choices.includes("approve_always") ? pending.request.alwaysRule : undefined;
    approvalAlways.hidden = rule === undefined;
    approvalAlways.replaceChildren(
      ...(rule === undefined ? [] : [`${t("chat.approval.alwaysSaves")} `, element("code", "chat__approval-rule", rule)]),
    );
    approvalActions.classList.toggle("chat__approval-actions--column", rule !== undefined);
    // The line that says what the card leaves out is the way to the terminal.
    const unshown = approvalUnshownLine(pending.request, options.openTerminal);
    approvalActions.replaceChildren(
      ...(rule === undefined
        ? [unshown ?? approvalTerminal, ...buttons]
        : [...(unshown ? [unshown] : []), ...buttons.reverse(), ...(unshown ? [] : [approvalTerminal])]),
    );
  };

  const paintAttention = () => {
    paintApproval();
    const { pending, answering, answered } = answers.question(runtime);
    question.show(pending, answering);
    const notice = attentionNotice(runtime);
    attention.hidden = notice === undefined || !approval.hidden || !question.node.hidden || answered;
    attentionText.textContent = notice ? attentionNoticeText(notice, runtime?.turnFailure) : "";
    load.blocked(!approval.hidden || !question.node.hidden || notice?.kind === "asking");
  };

  const paintComposer = () => {
    fitInput();
    // The placeholder is true whatever happens to a message. While one sent
    // now would wait, the line over the field says so, and a queued message
    // says it in its own caption. The button names it for a screen reader.
    const direct = sendsNow(admission(), queued !== undefined);
    send.setAttribute("aria-label", direct ? t("chat.composer.send") : t("chat.composer.queue"));
    send.disabled = !composerReady();
    const text = noteText(note, now());
    composerNote.hidden = text === "";
    // Set only when it changes: the line is read out as it changes.
    if (composerNote.textContent !== text) composerNote.textContent = text;
    if (text) frame.showHint(undefined);
    else if (load.moving() && attached().length) frame.showHint(t("agents.handover.pictures"));
    else frame.showHint(!queued && sendWaits(runtime, admission()) ? t("chat.composer.waits") : undefined);
  };

  /** The last answer, with the computer's clock its times are on. */
  let backgroundAnswer: { answer: BackgroundWorkAnswer; clock: Clock } | undefined;
  let backgroundFetching = false;
  let backgroundDrawn = "";
  let lastWorking: boolean | undefined;
  const agentWorking = () => runtime?.lifecycle === "running" && runtime.activity === "working";

  const schedule = createChatSchedule(
    { pollMs, watch: options.watch, follow: options.follow, load },
    { shown: () => transcript, refresh: () => void refresh(), tick: () => void refreshBackground(), offer },
  );
  /** Only the SSH stream is tied to a working turn. */
  const holdWatch = () => schedule.hold(visible && !disposed && (!!options.watch || (!fallback && agentWorking())));

  /** A streamed answer, read on from `from`; one during the chat's own read is read again after it. */
  function offer(answer: ConversationTranscriptAnswer, from: ConversationCursor | undefined): void {
    if (disposed || fallback) return;
    if (fetching) again = { force: again?.force ?? false };
    else applyAnswer(answer, from, transcript);
  }

  /** Show `answer`, read on from `from`, over `previous` (none for a whole read); one that cannot join reads again. */
  function applyAnswer(answer: ConversationTranscriptAnswer, from?: ConversationCursor, previous?: ChatTranscript): void {
    const step = applyAnswerFrom(previous, answer, from);
    if (step.kind === "read") void refresh();
    else applyStep(step);
  }

  const paintBackground = () => {
    const view =
      backgroundAnswer && agentWorking()
        ? backgroundWorkView(backgroundAnswer.answer, backgroundAnswer.clock())
        : null;
    const drawn = JSON.stringify(view);
    if (drawn === backgroundDrawn) return;
    backgroundDrawn = drawn;
    background.hidden = view === null;
    backgroundSummaryText.textContent = view?.summary ?? "";
    backgroundRows.replaceChildren(
      ...(view?.rows ?? []).map((row) => {
        const item = element("li", "chat__background-row");
        item.dataset.status = row.status;
        // The words beside it say where it stands, so the mark only draws it.
        const mark = agentDot(PROVIDER_TASK_STATUS[row.status].state, { decorative: true });
        item.append(
          mark,
          element("span", "chat__background-label", row.label),
          element("span", "chat__background-kind", row.kind),
          element("span", "chat__background-when", row.when),
        );
        return item;
      }),
      ...(view && view.hidden > 0
        ? [element("li", "chat__background-more", t("chat.backgroundWork.more", { n: view.hidden }))]
        : []),
    );
  };

  /** One background-work ask at a time, only while the agent works. */
  async function refreshBackground(): Promise<void> {
    if (!options.backgroundWork || disposed) return;
    if (!agentWorking()) {
      backgroundAnswer = undefined;
      paintBackground();
      return;
    }
    if (backgroundFetching) return;
    backgroundFetching = true;
    try {
      const next = await options.backgroundWork();
      if (!disposed) backgroundAnswer = { answer: next, clock: computerClock(now, next.now_unix_ms) };
    } catch {
      // A failed ask hides the line; the next tick asks again.
      if (!disposed) backgroundAnswer = undefined;
    } finally {
      backgroundFetching = false;
      if (!disposed) paintBackground();
    }
  }

  function paint(rows = false): void {
    if (rows) paintRows();
    paintOutgoing();
    paintStatus();
    paintAttention();
    paintBackground();
    paintComposer();
    followEnd();
  }

  const applyStep = (step: TranscriptStep) => {
    if (load.moving() && step.kind !== "show") return;
    if (step.kind === "fallback") {
      wait = undefined;
      if (fallback !== step.fallback) {
        fallback = step.fallback;
        stopPolling();
        holdWatch();
        options.fallBack(step.fallback);
      }
      paint();
      return;
    }
    if (step.kind === "wait") {
      wait = step.wait;
      paint();
      return;
    }
    wait = undefined;
    transcript = step.transcript;
    held.read(transcript);
    const settled = sent !== undefined && sentPromptSettled(sent, step.transcript);
    if (sent && settled) holdSentPictures(sentPicturePaths(sent, step.transcript), sent.pictures);
    if (settled) sent = undefined;
    holdWatch();
    paint(step.changed);
    // A prompt held behind the one just seen may go during the turn now.
    if (settled) deliver();
  };

  /** One transcript ask at a time; asks that arrive meanwhile run once after it. */
  async function refresh(force = false): Promise<void> {
    if (disposed || fallback) return;
    if (fetching) {
      again = { force: force || (again?.force ?? false) };
      return;
    }
    fetching = true;
    try {
      const after = force ? undefined : transcript?.cursor;
      const answer = await options.fetch(after);
      silentCloses = 0;
      if (!disposed) applyAnswer(answer, after, force ? undefined : transcript);
    } catch (error) {
      const failed = transcriptFailure(error, silentCloses);
      silentCloses = failed.silentCloses;
      if (!disposed) applyStep(failed.step);
    } finally {
      fetching = false;
      const next = again;
      again = undefined;
      if (next && !disposed) void refresh(next.force);
    }
  }

  /** Settle a delivery this controller owns, into its state and storage. */
  function settle(flight: Flight, result: DeliveryResult): void {
    delivering = false;
    const withdrawn = result.kind === "answer" && result.answer.prompt_while_working_negotiated === false;
    if (withdrawn) whileWorkingWithdrawn = true;
    const delivery = settleDelivery(flight.prompt, result, now());
    // A send made meanwhile added to the prompt in flight; this splits it again.
    const after = afterDelivery(flight.prompt, queued, delivery);
    queued = after.queued;
    if (after.returned) {
      if (disposed) {
        // Nowhere on screen to put it: stored as given back, for the next open.
        saveReturnedDraft(
          options.storage,
          key,
          after.returned.text,
          after.returned.reason,
          after.returned.pictures,
          after.returned.retryAtMs,
        );
        return;
      }
      giveBack(after.returned.text, after.returned, after.returned.pictures);
    } else {
      persist();
    }
    if (disposed) return;
    if (delivery.kind === "kept" && retryTimer === undefined && !(withdrawn && admission() === "later")) {
      // "Not now" waits for the next idle report; this is the floor under it,
      // for a refusal that raced a report already seen.
      retryTimer = setTimeout(() => {
        retryTimer = undefined;
        retryDue = true;
        deliver();
      }, pollMs);
    }
    if (after.sent !== undefined) {
      if (delivery.kind === "sent" && delivery.waiting) held.add(after.sent, transcript);
      else sent = flight.sent;
      if (note?.kind === "problem") note = undefined;
    }
    paint();
    if (after.sent !== undefined || after.returned) void refresh();
    // What was added during the delivery goes next, if the agent takes it now.
    if (after.sent !== undefined && queued) deliver();
  }

  /** Wait for a flight, and settle it if it is still this controller's. */
  async function follow(flight: Flight): Promise<void> {
    const result = await flight.result;
    if (flights.get(key) === flight) flights.delete(key);
    if (flight.owner === self) settle(flight, result);
  }

  /** Deliver the queued prompt if the agent takes it now. */
  function deliver(): void {
    const admitted = admission();
    if (disposed || !deliveryDue(queued, admitted, delivering, retryDue) || !queued) return;
    const prompt = queued;
    delivering = true;
    retryDue = false;
    // Marked before it leaves: an app that dies now finds it interrupted, not due.
    persist();
    paint();
    const flight: Flight = {
      prompt,
      // From the session's own turn count at this moment, not the last read.
      sent: sentPrompt(prompt.text, transcript, completedTurns(runtime), admitted, prompt.pictures),
      owner: self,
      result: options.send(prompt.text, prompt.target, prompt.pictures ?? [], ...(load.offered() ? [true] : [])).then(
        (answer): DeliveryResult => ({ kind: "answer", answer }),
        (error): DeliveryResult => ({ kind: "error", error }),
      ),
    };
    flights.set(key, flight);
    void follow(flight);
  }

  // What this session left behind: a delivery still in flight in this app, a
  // queued prompt, or text that was given back to the composer.
  const entry = loadChatEntry(options.storage, key);
  const inFlight = flights.get(key);
  if (inFlight) {
    inFlight.owner = self;
    delivering = true;
    queued = entry?.kind === "queued"
      ? {
          text: entry.prompt.text,
          ...(entry.prompt.pictures ? { pictures: entry.prompt.pictures } : {}),
          target: entry.prompt.target,
          queuedAtMs: entry.prompt.queuedAtMs,
        }
      : inFlight.prompt;
    void follow(inFlight);
  } else if (entry?.kind === "queued" && entry.prompt.interrupted) {
    // A closed app never heard back, so the computer may have written it.
    const reason = entry.picturesLost ? "uncertain_pictures_lost" : "uncertain";
    giveBack(entry.prompt.text, { reason }, entry.prompt.pictures);
  } else if (entry?.kind === "queued" && entry.picturesLost) {
    giveBack(entry.prompt.text, { reason: "pictures_lost" });
  } else if (entry?.kind === "queued") {
    queued = entry.prompt;
  } else if (entry?.kind === "returned") {
    input.value = entry.text;
    returned = returnedOf(entry);
    pictures?.putBack(entry.pictures ?? []);
    note = { kind: "returned", ...returned };
  }

  const submit = () => {
    if (!composerReady()) return;
    const result = enqueuePrompt(queued, input.value, target(), now(), attached());
    if (result.kind === "invalid") {
      note = { kind: "problem", problem: result.problem };
      paint();
      return;
    }
    queued = result.prompt;
    // Replaces any given-back text in storage: it is in this prompt now.
    returned = undefined;
    persist();
    input.value = "";
    pictures?.clear();
    note = undefined;
    frame.pin();
    paint();
    deliver();
  };
  send.addEventListener("click", submit);
  input.addEventListener("input", composerChanged);

  const startPolling = () => schedule.poll(!disposed && !fallback);
  const stopPolling = () => schedule.poll(false);

  paint(true);

  return {
    searching: () => !!load.following(),
    draft() {
      const episode = load.following();
      return episode ? { episode, text: input.value, pictures: attached(), held: held.texts() } : undefined;
    },
    restore(draft) {
      load.arrive(draft.episode);
      if (input.value !== draft.text) input.value = returnToComposer(draft.text, input.value);
      pictures?.putBack(draft.pictures.filter((p) => !attached().some((item) => item.id === p.id)));
      for (const text of draft.held) held.add(text);
      paint();
    },
    mount(container) {
      frame.mount(container);
      question.moved();
    },
    observe(next) {
      runtime = next;
      if (next?.lifecycle === "exited") load.ended();
      const mark = refreshMark(next);
      if (mark !== lastMark) {
        const first = lastMark === undefined;
        lastMark = mark;
        if (visible && !first) void refresh();
      }
      const working = agentWorking();
      if (working !== lastWorking) {
        lastWorking = working;
        if (visible) void refreshBackground();
      }
      holdWatch();
      paint();
      deliver();
    },
    setVisible(next) {
      if (visible === next) return;
      visible = next;
      followStatus(visible);
      if (visible) {
        void refresh();
        void refreshBackground();
        startPolling();
      } else {
        // Hidden by a tab switch or a covering screen: the person left the field.
        frame.release();
        load.hide();
        stopPolling();
      }
      holdWatch();
    },
    dispose() {
      disposed = true;
      load.hide();
      followStatus(false);
      answers.dispose();
      stopPolling();
      holdWatch();
      log.dispose();
      // A picture still being made ready then has no chat to change.
      pictures?.clear();
      if (retryTimer !== undefined) clearTimeout(retryTimer);
      retryTimer = undefined;
    },
  };
}
