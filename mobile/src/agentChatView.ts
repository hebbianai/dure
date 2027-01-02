/**
 * The chat of a chat-owned agent (#562): its timeline, the requests waiting
 * for the person, and a composer. There is no terminal behind it.
 *
 * # Why a controller
 *
 * As in `chatView.ts`: the app redraws a screen by replacing its tree, and a
 * chat drawn that way would lose the draft and the place in the history on
 * every redraw. One node lives as long as the screen and is mounted into each
 * new tree; what changes is painted onto it in place.
 *
 * # What it asks and when
 *
 * The timeline is asked for when the chat is shown, after each action, on
 * pull-to-refresh, and on an interval while it is shown — faster while a turn
 * runs or a request waits (`agentChatActive`). The computer decides where a
 * message goes; the chat says what it decided.
 *
 * Where the computer can tell the chat of a change (`watch`), the chat holds
 * a watch while it is shown and asks again on each change, so an answer grows
 * as it is written (`hubWatch.ts`). The interval stays as the fallback, at the
 * idle pace while the watch is taken (`pollDelay`).
 */

import "./agentChatView.css";
import { createAgentLoadRow, type LoadOptions } from "./agentLoadRow";
import { waitsForHandover } from "./agentLoadWire";
import { missingReceipts, waitingRow } from "./handoverMessages";
import { contextCaption } from "./agentChatContextView";
import { QUEUED_WITHOUT_TURN_MS, queuedUntilRunning } from "@/lib/agents/chat/queuedUntilRunning";
import {
  AGENT_CHAT_ACTIVE_POLL_MS,
  AGENT_CHAT_IDLE_POLL_MS,
  type AgentChatFallback,
  type AgentChatNotice,
  type AgentChatRecovery,
  type AgentChatStep,
  type AgentChatTurnFailure,
  type AgentChatWait,
  actionError,
  actionNotice,
  agentChatProviderExited,
  agentChatResponding,
  applyTimelineAnswer,
  canSwitchAccount,
  deletedMessages,
  lastTurnFailure,
  standingFailure,
  mergeOlder,
  phoneResends,
  pollDelay,
  shownItems,
  timelineFailure,
  toolRunCall,
  turnFailures,
  unconfirmedMessages,
} from "./agentChat";
import type { TurnFailurePresentation } from "@/lib/agents/chat/turnFailureReason";
import { failedTurnRow, failureLook } from "./agentChatFailureRow";
import { itemRow, personRow } from "./agentChatRow";
import type { ReplyKey } from "./personalKept";
import { bindAgentComposer } from "./agentChatComposer";
import type { GoesOn } from "./goesOn";
import { openedDiffs } from "./agentChatFiles";
import { limitResetsText } from "./agentRowText";
import {
  addPermissionAnswers,
  permissionRules,
  permissionTitle,
  sendAgentChatAnswer,
} from "./agentChatPending";
import { type QuestionDraft, questionCard } from "./agentChatQuestionCard";
import { parsePendingReconnect } from "@/lib/agents/chat/agentPendingPresentation";
import type { CopyText } from "./chatCodeBlock";
import { chatStatusClock, compactionCaption, createWorkingStatus, type LiveTurn, turnStatus } from "./workingTurn";
import { createChatFrame } from "./chatFrame";
import { messageRow, queuedLook } from "./chatMessageRow";
import { queuedNoticeRow, queuedPreviewTruncated } from "./chatNoticeRow";
import { type CloudAnswers, pushMessage, waitingChanges } from "./cloudChanges";
import { type AgentChatHeader, type AgentChatHeaderActions, createAgentChatPage } from "./agentChatScreen";
import { gatherToolRuns, isToolRun } from "./chatTools";
import { toolRunRow } from "./chatToolRun";
import { element, loader, withMessageLang } from "./dom";
import { type ChatWatch, createChatWatch } from "./hubWatch";
import { t } from "./i18n";
import { chatItemNotice } from "./agentChatItemNotice";
import type { AgentChatPending } from "./agentChatPendingWire";
import type { AllowRefusals } from "./allowRefusals";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import type { AgentChatAction, AgentChatActionAnswer, AgentChatTimelineAnswer } from "./ipc";
import { newActionId } from "./actionId";
import { keepReadingCards } from "./requestCardsScroll";
import { createRequestPresses } from "./requestPress";
import type { GoOnFailure } from "./unfinishedChoices";
import { createAgentChatUnfinishedArea } from "./unfinishedNotice";

export interface AgentChatViewOptions extends LoadOptions {
  readonly replyKey?: ReplyKey;
  readonly agentName?: string;
  readonly works?: () => true | LiveTurn | undefined;
  /** Read the newest rows, or those before `before`. */
  readonly fetch: (before?: number) => Promise<AgentChatTimelineAnswer>;
  /** `undefined`: the approval sheet did not pass, so nothing was sent. */
  readonly act: (action: AgentChatAction) => Promise<AgentChatActionAnswer | undefined>;
  /** The Allows this agent's computer refused, shared with its Needs you card. */
  readonly refusals: AllowRefusals;
  /** What the person answered about its changes in the cloud. */
  readonly cloudAnswers: CloudAnswers;
  /** What a code block's copy button calls. */
  readonly copyText: CopyText;
  /** Opens a page in the system browser, and says so when it can't. */
  readonly openLink: (url: string) => void;
  /** The current catalog observation, for a timeline missing the cause. */
  readonly turnFailure?: () => TurnFailurePresentation | undefined;
  /** When the usage limit that stopped the agent resets, as its computer's
   * listing says it now (#4588). */
  readonly limitResetsAtMs?: () => number | undefined;
  /** Whether Dure goes on by itself after the latest failure, a fault that
   * passes, as its computer's listing says it now (#4529): `goesOn` once it
   * listed the wait. */
  readonly repairs?: () => { readonly goesOn?: GoesOn } | undefined;
  /** Resolve the account action against the current routes, including at press time. */
  readonly switchAccount?: () => (() => void) | undefined;
  /** Optional destructive removal action offered beside recovery actions on failed turns. */
  readonly onRemove?: () => void;
  /** What stands where the composer stands, for an agent that ended: the
   * conversation is read, and the agent is asked for nothing. */
  readonly closed?: HTMLElement;
  /** Quiet unfinished-agent bar above the composer when idle with no higher-priority state (#4859). */
  readonly unfinished?: (sendGoOn: (actionId: string) => Promise<GoOnFailure | undefined>) => HTMLElement | undefined;
  /**
   * Be told when the conversation changes (`ipc.hubAgentChatWatch`): resolves
   * with the function that stops the watch. Absent where the computer cannot
   * tell; the chat then only asks on its interval.
   */
  readonly watch?: ChatWatch;
  readonly activePollMs?: number;
  readonly idlePollMs?: number;
  /** The first wait before watching again (`rewatchDelay`). */
  readonly rewatchMs?: number;
  /** Names each press (`actionId.newActionId`). */
  readonly actionId?: () => string;
}

export interface AgentChatController {
  hasDraft(key?: ReplyKey): boolean;
  restoreReply(): void;
  mount(container: HTMLElement): void;
  /** Asks and watches only while shown. */
  setVisible(visible: boolean): void;
  /** Its computer's listing may have changed: whether the agent compacts, or
   * when the limit that stopped it resets. */
  listed(): void;
  dispose(): void;
}

const WAIT_TEXT: Record<AgentChatWait, string> = {
  unreachable: "agentChat.wait.unreachable",
  unavailable: "agentChat.wait.unavailable",
  agent_not_found: "agentChat.wait.agentNotFound",
  unknown: "agentChat.wait.unknown",
};

const AGENT_CHAT_FALLBACK_TEXT: Record<AgentChatFallback, string> = {
  update_desktop: "agentChat.fallback.updateDesktop",
  update_phone: "agentChat.fallback.updatePhone",
};

function noticeText(notice: AgentChatNotice): string {
  return t(notice.key, notice.values);
}

export function createAgentChatView(options: AgentChatViewOptions): AgentChatController {
  const activeMs = options.activePollMs ?? AGENT_CHAT_ACTIVE_POLL_MS;
  const idleMs = options.idlePollMs ?? AGENT_CHAT_IDLE_POLL_MS;
  const actionId = options.actionId ?? newActionId;

  let timeline: AgentChatTimeline | undefined;
  let wait: AgentChatWait | undefined;
  let fallback: AgentChatFallback | undefined;
  let silentCloses = 0;
  let notice: AgentChatNotice | undefined;
  /** The message on its way, drawn until the timeline carries it. */
  let sending: string | undefined;
  let resending: string | undefined;
  const refusals = new Map<string, number>();
  const problems = new Map<string, string>();
  /** The failure Try again was pressed on, until the timeline moves past it:
   * a read the computer answered before the message arrived still shows it. */
  let retried: number | undefined;
  let interrupting = false;
  let answering: string | undefined;
  let loadingOlder = false;
  let fetching: number | undefined;
  let again = false;
  let visible = false;
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let held: string[] = [];
  let generation = 0;
  let replacing = false;
  const load = createAgentLoadRow(options.closed ? {} : options, false, paint, (replace) => {
    // Sequence numbers start over. Keep the old page visible until its
    // replacement arrives, then apply that answer without merging history.
    ++generation;
    replacing = replace;
    fallback = undefined;
    wait = undefined;
    void refresh();
  });
  const paused = () => !!load.following() || (!!timeline && load.starting());
  const watcher = options.watch
    ? createChatWatch(options.watch, load, {
        changed: () => void refresh(),
        // Back to the active pace until a watch is taken again.
        ended: () => schedule(),
        rewatchMs: options.rewatchMs,
      })
    : undefined;
  /** Hold the watch while the chat is shown and usable. */
  const holdWatch = () => watcher?.hold(visible && !disposed ? "conversation" : undefined);
  /** Per pending question card: chosen options and own words, by question. */
  const drafts = new Map<string, QuestionDraft>();
  /** The connectors whose page was opened from here, by request. */
  const opened = new Set<string>();
  const diffs = openedDiffs();

  const older = element("button", "agent-chat__older", t("agentChat.older"));
  older.type = "button";
  const cards = element("div", "agent-chat__cards");
  const unfinishedArea = options.unfinished
    ? createAgentChatUnfinishedArea({
        canShow: () =>
          !!timeline && !timeline.turn && !fallback && !options.closed &&
          sending === undefined && timeline.pending.length === 0 &&
          standingFailure(timeline) === undefined && !load.active(),
        render: options.unfinished,
        sendGoOn: (id) => sendMessage(t("agents.chat.recovery.goOnMessage"), id),
        formatNotice: noticeText,
        afterSend: (failed) => {
          if (disposed) return;
          if (failed) notice = undefined;
          paint();
          void refresh();
        },
        resized: () => followEnd(),
      })
    : undefined;
  const stop = element("button", "agent-chat__stop", t("agentChat.stop"));
  stop.type = "button";
  const frame = createChatFrame({
    className: "agent-chat",
    top: older,
    aboveComposer: unfinishedArea ? [cards, unfinishedArea.root, load.node] : [cards, load.node],
    composerControls: [stop],
    closed: options.closed,
    refresh: () => void refresh(),
  });
  const { outgoing, status, note: composerNote, input, send, followEnd, fitInput } = frame;
  const context = contextCaption();
  input.placeholder = t("chat.composer.placeholder");
  send.setAttribute("aria-label", t("chat.composer.send"));

  let rowsDrawn = "";
  let queuedWithoutTurn = false;
  let queueTimer: ReturnType<typeof setTimeout> | undefined;
  const resetQueueWait = () => {
    if (queueTimer !== undefined) clearTimeout(queueTimer);
    queueTimer = undefined;
    queuedWithoutTurn = false;
  };
  const updateQueueWait = () => {
    if (!visible || !timeline || timeline.turn || !timeline.queued.length) {
      resetQueueWait();
    } else if (queueTimer === undefined && !queuedWithoutTurn) {
      queueTimer = setTimeout(() => {
        queueTimer = undefined;
        queuedWithoutTurn = true;
        paint();
      }, QUEUED_WITHOUT_TURN_MS);
    }
  };
  const goesOnPresses = createRequestPresses();
  // The rows the person opened (a summary, a run of tools), by key.
  const openedRows = new Set<string>();
  const paintRows = (queuedHint: string, compacting?: string) => {
    older.hidden = timeline?.older == null;
    older.disabled = loadingOlder;
    // Only the failure the agent stands on: an earlier one's limit is not known.
    const standing = timeline && standingFailure(timeline);
    const listed = standing === undefined ? undefined : options.turnFailure?.();
    const current = timeline && lastTurnFailure(timeline, listed);
    const canSwitch = !options.closed && canSwitchAccount(current) && !!options.switchAccount?.();
    const resets = current?.atLimit ? limitResetsText(options.limitResetsAtMs?.()) : undefined;
    const repairs = standing === undefined || options.closed ? undefined : options.repairs?.();
    const waiting = timeline && !options.closed && sending === undefined ? waitingChanges(timeline) : undefined;
    const asks = waiting && !options.cloudAnswers.has(waiting) ? waiting : undefined;
    load.blocked(!!timeline?.pending.length || !!asks);
    const moving = load.moving();
    const drawn = JSON.stringify([
      listed,
      canSwitch,
      timeline?.items,
      timeline?.live_text,
      timeline?.turn,
      timeline?.latest_failure,
      timeline?.queued,
      timeline?.history_complete,
      resending,
      [...problems],
      queuedHint, held, moving, load.active(),
      compacting,
      sending,
      retried,
      resets,
      repairs,
      asks?.sequence,
      fallback,
    ]);
    if (drawn === rowsDrawn) return;
    rowsDrawn = drawn;
    const shown = shownItems(timeline?.items ?? []);
    const missing = missingReceipts(held, timeline);
    const deleted = deletedMessages(timeline?.items ?? []);
    const inPlace = shown.filter((item) => item.kind === "message" && item.held && !deleted.has(item.client_message_id ?? "")).length;
    const caption = load.waiting(inPlace + (timeline?.queued.length ?? 0) + missing.length);
    const failures = timeline ? turnFailures(timeline, listed) : new Map<number, AgentChatTurnFailure>();
    const unconfirmed = unconfirmedMessages(timeline?.items ?? []);
    const look = (failed: AgentChatTurnFailure, sequence: number | undefined, quiet: boolean) =>
      failureLook(failed, {
        stands: sequence === standing,
        missingCause: !listed && sequence !== undefined && !failures.has(sequence),
        quiet,
        closed: options.closed !== undefined,
        canSwitch,
        repairs,
        resets: sequence === timeline?.latest_failure?.sequence ? resets : undefined,
      });
    const offers = timeline && !moving && !options.closed && !fallback && (sending === undefined || resending !== undefined)
      ? phoneResends(timeline, refusals) : undefined;
    frame.keepPlace(() =>
      frame.showRows(
        gatherToolRuns(shown, toolRunCall).flatMap((item) => {
          if (isToolRun(item)) return [toolRunRow(item, openedRows)];
          if (moving && item.kind === "status" && item.state === "session_exited") return [];
          const sequence = item.kind === "status" ? item.sequence : undefined;
          const failed = sequence === undefined ? undefined : failures.get(sequence);
          // Nothing to offer while a message is on its way, or once it was
          // sent again from this failure.
          const quiet = moving || sending !== undefined || sequence === retried;
          // A start's delivery line belongs to its failed turn. A steer's
          // stands directly under the message.
          const id = item.kind === "message" || (item.kind === "status" && failed?.unconfirmed)
            ? item.client_message_id : undefined;
          const line = item.kind === "message" && id ? unconfirmed.get(id) : undefined;
          const row = itemRow(item, {
            compacting: caption ?? compacting,
            copyText: options.copyText,
            opened: openedRows,
            failure: failed && look(failed, sequence, quiet),
            presses: goesOnPresses,
            unconfirmed: line,
            deleted: item.kind === "message" && deleted.has(item.client_message_id ?? ""),
            again: id && (line || failed?.unconfirmed) && offers?.has(id)
              ? { disabled: sending !== undefined, why: problems.get(id), send: () => void sendAgain(id) }
              : undefined,
            recover: (recovery) => {
              if (sequence !== undefined) recover(sequence, recovery);
            },
            ...(options.onRemove && !quiet ? { onRemove: options.onRemove } : {}),
            ...(asks && item.kind === "cloud_changes" && item.sequence === asks.sequence
              ? { question: { off: fallback !== undefined, bring: () => void bring(asks), notNow: () => {
                  options.cloudAnswers.notNow(asks);
                  paint();
                } } }
              : {}),
          });
          return row ? [row] : [];
        }),
      ),
    );
    outgoing.replaceChildren();
    // The current failure can precede this page. Once its own row arrives,
    // that row alone carries the reason and any retry the timeline supports.
    if (current && !failures.has(current.sequence) && !options.closed && sending === undefined) {
      const quiet = moving || current.sequence === retried;
      outgoing.append(failedTurnRow(
        look(current, current.sequence, quiet), goesOnPresses,
        (choice) => recover(current.sequence, choice), quiet ? undefined : options.onRemove,
      ));
    }
    const live = timeline?.turn ? timeline.live_text?.trim() : undefined;
    if (live) {
      const row = messageRow("agent", live, false, options.copyText);
      row.classList.add("agent-chat__live");
      outgoing.append(row);
    }
    for (const [index, queued] of (timeline?.queued ?? []).entries()) {
      const queuedNotice = chatItemNotice(queued.notice);
      const row = queuedNotice
        ? queuedNoticeRow(queuedNotice, queued.preview, options.copyText, openedRows, `queued:${index}`)
        : personRow(queued.preview, false, options.copyText);
      if (!queuedNotice && queuedPreviewTruncated(queued.preview)) {
        row.append(element("p", "chat__truncated", t("chat.inbox.truncated")));
      }
      outgoing.append(queuedLook(row, caption ?? compacting ?? t(queuedHint)));
    }
    for (const text of missing) outgoing.append(waitingRow(text, options.copyText, caption));
    if (sending !== undefined && !resending && (!moving || missingReceipts([sending], timeline).length)) {
      outgoing.append(
        queuedLook(
          messageRow("user", sending, false, options.copyText),
          loader(12),
          element("span", undefined, t("chat.queue.sending")),
        ),
      );
    }
  };

  const followStatus = chatStatusClock(status);
  const showTurn = createWorkingStatus(status);
  const paintStatus = (turn: true | LiveTurn | undefined) => {
    const parts: Node[] = [];
    const shown = typeof turn === "object" ? turnStatus(turn) : undefined;
    if (fallback) {
      parts.push(element("span", undefined, t(AGENT_CHAT_FALLBACK_TEXT[fallback])));
      const retry = element("button", "chat__meta-action", t("chat.retry"));
      retry.type = "button";
      retry.addEventListener("click", () => {
        fallback = undefined;
        silentCloses = 0;
        paint();
        void refresh();
        holdWatch();
      });
      parts.push(retry);
    } else if (wait && !load.moving()) {
      parts.push(element("span", undefined, t(WAIT_TEXT[wait])));
    } else if (!timeline) {
      parts.push(loader(12), element("span", undefined, t("chat.loading")));
    } else if (typeof turn === "object" && shown && shown.kind !== "working" && shown.kind !== "unconfirmed") {
      showTurn(shown, turn.turnClock);
      load.compactingShown(shown.kind === "compacting");
      status.hidden = false;
      followStatus(visible && !disposed);
      return;
    } else if (timeline.turn) {
      // While the turn's own message is held, that message says so.
      if (agentChatResponding(timeline)) parts.push(loader(12), element("span", undefined, t("chat.status.working")));
    } else if (
      !held.length &&
      !timeline.latest_failure &&
      timeline.items.every((item) => item.kind === "skipped_hooks" || item.kind === "message_deleted") &&
      sending === undefined
    ) {
      // Hooks that don't run are no conversation yet, and neither is a row
      // that says a message was deleted without that message.
      parts.push(element("span", undefined, t("chat.empty")));
    }
    status.replaceChildren(...parts);
    load.compactingShown(false);
    status.hidden = parts.length === 0;
    followStatus(visible && !disposed);
  };

  const answer = async (
    pending: AgentChatPending,
    value: (AgentChatAction & { kind: "answer" })["answer"],
  ) => {
    if (answering) return;
    answering = pending.request_id;
    paint();
    let cancelled = false;
    try {
      const outcome = await sendAgentChatAnswer(pending.request_id, value, {
        act: options.act,
        actionId,
      });
      if (disposed) return;
      if (outcome.state === "done") {
        notice = undefined;
        drafts.delete(pending.request_id);
      } else if (outcome.state === "failed") {
        if (outcome.answerOnComputer) {
          options.refusals.keep(pending.request_id, outcome.notice);
          notice = undefined;
        } else {
          notice = outcome.notice;
        }
      } else {
        cancelled = true;
      }
    } finally {
      answering = undefined;
    }
    paint();
    if (!cancelled) void refresh();
  };

  const permissionCard = (pending: AgentChatPending & { kind: "permission" }) => {
    const card = element("div", "agent-chat__card");
    const { groups, changes } = diffs.forRequest(pending.request_id, pending);
    const rules = permissionRules(pending);
    const refusedNotice = options.refusals.of(pending.request_id);
    card.append(element("p", "agent-chat__card-title", permissionTitle(rules, groups.length > 0)), ...groups);
    if (rules.summary) card.append(element("pre", "chat__approval-summary", rules.summary));
    if (!rules.allowable) card.append(element("p", "agent-chat__card-hint", t("agentChat.permission.hint")));
    if (refusedNotice) {
      const problem = element("p", "agent-chat__card-problem", t(refusedNotice.key, refusedNotice.values));
      problem.setAttribute("role", "alert");
      card.append(problem);
    }
    const actions = element("div", "agent-chat__card-actions");
    addPermissionAnswers(actions, {
      card, key: pending.request_id, rules, changes, refused: refusedNotice !== undefined, presses, surface: "chat",
      sending: () => answering !== undefined,
      answer: (value) => void answer(pending, value),
    });
    card.append(actions);
    return card;
  };

  /** Opening the page answers nothing: the provider tries the tool again at
   * the answer, so that waits until the person says they are done. */
  const reconnectCard = (pending: AgentChatPending & { kind: "reconnect" }) => {
    const reconnect = parsePendingReconnect({
      reconnect: pending,
      presentation: { description: pending.message },
    });
    const card = element("div", "agent-chat__card");
    card.append(
      element("p", "agent-chat__card-title", t("agentChat.reconnect.title", { connector: pending.connector })),
    );
    const actions = element("div", "agent-chat__card-actions agent-chat__card-actions--column");
    const press = (label: string, solid: boolean, pressed: () => void) => {
      const button = element(
        "button",
        `pair-button pair-button--${solid ? "solid" : "outline"}`,
        t(`agentChat.reconnect.${label}`),
      );
      button.type = "button";
      presses.wire(button, pending.request_id, () => answering !== undefined, pressed);
      actions.append(button);
    };
    const say = (reconnected: boolean) => () => void answer(pending, { kind: "reconnect", reconnected });
    if (reconnect) {
      const { host, message, url } = reconnect;
      if (message) card.append(withMessageLang(element("p", "agent-chat__card-hint", message), message));
      card.append(element("p", "agent-chat__card-hint", t("agentChat.reconnect.opens", { host })));
      const wasOpened = opened.has(pending.request_id);
      press("open", !wasOpened, () => {
        opened.add(pending.request_id);
        options.openLink(url);
        paintCards();
      });
      press("done", wasOpened, say(true));
    } else {
      card.append(element("p", "agent-chat__card-hint", t("agentChat.pending.elsewhere")));
    }
    press("decline", false, say(false));
    card.append(actions);
    return card;
  };

  const presses = createRequestPresses();
  let cardsDrawn = "";
  const paintCards = () => {
    const pending = fallback ? [] : (timeline?.pending ?? []);
    const drawn = JSON.stringify([pending, answering, [...opened], pending.map((request) => options.refusals.of(request.request_id))]);
    if (drawn === cardsDrawn) return;
    cardsDrawn = drawn;
    const ids = pending.map((request) => request.request_id);
    presses.place(ids);
    diffs.keep(ids);
    const cardFor = (request: AgentChatPending) => {
      if (request.kind === "permission") return permissionCard(request);
      if (request.kind === "question") return questionCard(request, drafts, presses, answering, answer);
      if (request.kind === "reconnect") return reconnectCard(request);
      const card = element("div", "agent-chat__card");
      card.append(element("p", "agent-chat__card-title", t("agentChat.pending.elsewhere")));
      return card;
    };
    keepReadingCards(cards, () => {
      cards.replaceChildren(
        ...pending.map((request) => {
          const card = cardFor(request);
          card.dataset.request = request.request_id;
          return card;
        }),
      );
      cards.hidden = pending.length === 0;
    });
    for (const kept of [drafts, opened]) {
      for (const id of kept.keys()) {
        if (!pending.some((request) => request.request_id === id)) kept.delete(id);
      }
    }
  };

  let drawnCaption: string | undefined;
  const paintComposer = () => {
    fitInput();
    send.disabled = !canSend(input.value);
    stop.hidden = !timeline?.turn || timeline.turn.cannot_stop === true || fallback !== undefined;
    stop.disabled = interrupting;
    composerNote.hidden = notice === undefined;
    // The send receipt can arrive before the queued row.
    composerNote.textContent = notice?.key === "agentChat.sent.queued" && drawnCaption
      ? drawnCaption : notice ? noticeText(notice) : "";
  };

  function paintMessages(listingOnly = false): void {
    const turn = options.works?.();
    paintStatus(turn);
    const caption = typeof turn === "object" && turn.compactingSinceMs !== undefined
      ? compactionCaption(options.agentName) : undefined;
    // The listing also says what becomes of the failure that stands.
    if (listingOnly && caption === drawnCaption && !(timeline && standingFailure(timeline) !== undefined)) return;
    drawnCaption = caption;
    const waitsForSession = queuedUntilRunning({
      runtimeRepair: false,
      providerExit: !!timeline && agentChatProviderExited(timeline),
      queuedWithoutTurn: queuedWithoutTurn && caption === undefined,
    });
    // A receipt promising delivery at turn end would contradict the row.
    if (notice?.key === "agentChat.sent.queued") {
      if ((waitsForSession || caption) && timeline?.queued.length) notice = undefined;
      if (listingOnly) paintComposer();
    }
    paintRows(waitsForSession ? "agentChat.queuedUntilRunning" : "agentChat.queued", waitsForSession ? undefined : caption);
  }

  function paint(): void {
    paintMessages();
    paintCards();
    unfinishedArea?.paint();
    paintComposer();
    followEnd();
  }

  const applyStep = (step: AgentChatStep) => {
    if (load.moving() && step.kind !== "show") return;
    if (step.kind !== "wait") context.show(visible && step.kind === "show" ? step.timeline : undefined);
    if (step.kind === "fallback") {
      wait = undefined;
      fallback = step.fallback;
      holdWatch();
    } else if (step.kind === "wait") {
      wait = step.wait;
    } else {
      wait = undefined;
      timeline = step.timeline;
      replacing = false;
      if (!load.moving()) held = [];
      updateQueueWait();
      if (timeline.turn || timeline.latest_failure?.sequence !== retried) retried = undefined;
    }
    paint();
  };

  function schedule(): void {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    if (!visible || disposed || fallback) return;
    timer = setTimeout(() => {
      timer = undefined;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") {
        schedule();
        return;
      }
      void refresh();
    }, pollDelay(timeline, watcher?.watched() ?? false, activeMs, idleMs));
  }

  /** One read at a time; one asked meanwhile runs after it. */
  async function refresh(): Promise<void> {
    if (disposed || fallback) return;
    if (paused()) return schedule();
    if (fetching !== undefined) {
      if (!replacing || fetching !== generation) again = true;
      return;
    }
    const current = generation;
    fetching = current;
    try {
      const answer = await options.fetch();
      if (generation !== current || paused()) return;
      silentCloses = 0;
      if (!disposed) applyStep(applyTimelineAnswer(replacing ? undefined : timeline, answer));
    } catch (error) {
      if (generation !== current || paused()) return;
      const failed = timelineFailure(error, silentCloses);
      silentCloses = failed.silentCloses;
      if (!disposed) applyStep(failed.step);
    } finally {
      fetching = undefined;
      if (again && !disposed) {
        again = false;
        void refresh();
      } else {
        schedule();
      }
    }
  }

  older.addEventListener("click", async () => {
    const before = timeline?.older;
    if (before == null || loadingOlder || replacing || paused()) return;
    loadingOlder = true;
    const current = generation;
    paint();
    try {
      const answer = await options.fetch(before);
      if (!disposed && current === generation && timeline && answer.outcome === "timeline" && answer.timeline) {
        timeline = mergeOlder(timeline, answer.timeline);
      }
    } catch {
      // The button stays; the next press asks again.
    } finally {
      loadingOlder = false;
      rowsDrawn = "";
      if (!disposed) paint();
    }
  });

  function canSend(text: string): boolean {
    return sending === undefined && text.trim() !== "" && fallback === undefined;
  }

  /** Send `text` as the person's message: the composer's, or a failed turn's again. */
  const sendMessage = async (
    text: string,
    id = actionId(),
    original?: string,
    expectedInteractionSessionId?: string,
  ): Promise<{ readonly result?: AgentChatActionAnswer; readonly said?: AgentChatNotice }> => {
    let result: AgentChatActionAnswer | undefined;
    let said: AgentChatNotice | undefined;
    sending = text;
    const handingOver = load.active();
    resending = original;
    if (original) problems.delete(original);
    else {
      notice = undefined;
      frame.pin();
    }
    paint();
    try {
      result = await options.act({ kind: "send", actionId: id, text, ...(expectedInteractionSessionId ? { expectedInteractionSessionId } : {}) });
      if (result && waitsForHandover(result) && (handingOver || load.active())) held.push(text);
      else said = result && actionNotice("send", result);
    } catch (error) {
      const { step } = timelineFailure(error, 0);
      said = step.kind === "fallback"
        ? { key: AGENT_CHAT_FALLBACK_TEXT[step.fallback], giveBack: true }
        : actionError("send");
    } finally {
      sending = undefined;
      resending = undefined;
    }
    if (disposed) return { result, said };
    if (original) {
      // Only a provider rejection leaves a refused receipt. A missing
      // answer or a refusal before the write retries the same press.
      if (result?.state === "refused" && result.code === "rejected")
        refusals.set(original, (refusals.get(original) ?? 0) + 1);
      if (said?.giveBack) problems.set(original, noticeText(said));
      else if (!result) problems.set(original, noticeText(actionError("send")));
    } else notice = said;
    return { result, said };
  };
  async function sendAgain(original: string): Promise<void> {
    if (!timeline || disposed || options.closed || load.moving()) return;
    const message = phoneResends(timeline, refusals).get(original);
    if (!message || !canSend(message.message)) return;
    await sendMessage(message.message, message.actionId, original);
    if (disposed) return;
    paint();
    void refresh();
  }

  const { restoreReply, sendWords } = bindAgentComposer({
    key: options.replyKey, input, send, canSend, paintComposer, actionId,
    available: () => visible && !disposed && !options.closed && sending === undefined,
    explain: (key) => { notice = { key, giveBack: true }; },
    clearReplyNote: () => { if (notice?.giveBack) notice = undefined; },
    submit: async (text, retry) => {
      const { result } = await sendMessage(text, retry?.clientId, undefined, retry?.interactionSessionId);
      return disposed ? undefined : { result, giveBack: notice?.giveBack === true };
    },
    settled: () => { paint(); void refresh(); },
  });

  /** Ask the agent to push `changes`. Where that did not go, the question
   * stands again, so the box stays as the person left it. */
  async function bring(changes: NonNullable<ReturnType<typeof waitingChanges>>): Promise<void> {
    if (!canSend(pushMessage(changes))) return;
    const { id, text } = options.cloudAnswers.press(changes, actionId);
    options.cloudAnswers.settle(changes, (await sendMessage(text, id)).result);
    if (disposed) return;
    paint();
    void refresh();
  }

  /** Do what the failure at `sequence` offers. */
  function recover(sequence: number, recovery: AgentChatRecovery): void {
    if (recovery.kind === "switch_account") {
      const change = options.switchAccount?.();
      change?.();
    } else if (canSend(recovery.text)) {
      retried = sequence;
      void sendWords(recovery.text);
    }
  }

  stop.addEventListener("click", async () => {
    const turn = timeline?.turn;
    if (!turn || interrupting) return;
    interrupting = true;
    paintComposer();
    try {
      const result = await options.act({ kind: "interrupt", actionId: actionId(), turnId: turn.turn_id });
      if (disposed) return;
      // A turn that already ended is what the person wanted.
      notice = !result || (result.state === "refused" && result.code === "not_running")
        ? undefined
        : actionNotice("interrupt", result);
    } catch {
      if (disposed) return;
      notice = actionError("interrupt");
    } finally {
      interrupting = false;
    }
    paint();
    void refresh();
  });

  paint();

  return {
    hasDraft: (key) => !!input.value.trim() && (!key || (options.replyKey?.hubId === key.hubId && options.replyKey.agentId === key.agentId)),
    restoreReply,
    listed() {
      paintMessages(true);
      unfinishedArea?.paint();
      followEnd();
    },
    mount(container) {
      frame.mount(container);
      context.mount(container);
    },
    setVisible(next) {
      if (visible === next) return;
      visible = next;
      followStatus(visible);
      if (visible) {
        restoreReply();
        void refresh();
      } else {
        load.hide();
        context.show();
        frame.release();
        resetQueueWait();
        if (timer !== undefined) clearTimeout(timer);
        timer = undefined;
      }
      holdWatch();
    },
    dispose() {
      load.hide();
      context.show();
      disposed = true;
      followStatus(false);
      resetQueueWait();
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
      holdWatch();
    },
  };
}

/** One page of a chat, for a screen that is drawn anew. */
export function renderAgentChatScreen(
  model: AgentChatHeader,
  { chat, ...actions }: AgentChatHeaderActions & { readonly chat: (container: HTMLElement) => void },
): HTMLElement {
  return createAgentChatPage(chat).show(model, actions);
}
