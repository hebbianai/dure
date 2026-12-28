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
import { turnErrorDetail } from "@/lib/agents/chat/turnFailureReason";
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
  choose,
  lastTurnFailure,
  standingFailure,
  mergeOlder,
  pollDelay,
  questionAnswers,
  shownItems,
  statusKey,
  timelineFailure,
  toolRunCall,
  turnFailures,
  unconfirmedKey,
  unconfirmedMessage,
  unconfirmedMessages,
} from "./agentChat";
import { detailText, failedTurnRow, failureLook, type FailureLook } from "./agentChatFailureRow";
import type { GoesOn } from "./goesOn";
import { openedDiffs } from "./agentChatFiles";
import { limitResetsText } from "./agentRowText";
import {
  addPermissionAnswers,
  hasOptionDescriptions,
  permissionRules,
  permissionTitle,
  questionOptionButton,
  sendAgentChatAnswer,
} from "./agentChatPending";
import { splitPromptAttachments } from "@/lib/agents/attachmentPrompt";
import { parsePendingReconnect } from "@/lib/agents/chat/agentPendingPresentation";
import iconArrowUpRight from "./assets/icon-arrow-up-right.svg";
import { attachedFiles } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import { chatStatusClock, compactionCaption, type LiveTurn, workingWords } from "./workingTurn";
import { createChatFrame, type LogRow } from "./chatFrame";
import { messageRow, queuedLook, withMeta } from "./chatMessageRow";
import { noticeRow, queuedNoticeRow } from "./chatNoticeRow";
import { skippedHooksRow } from "./chatSkippedHooksRow";
import { type CloudNotNow, cloudChangesRow, type CloudQuestion, knownPlace, pushMessage, waitingChanges } from "./cloudChanges";
import { summaryRow } from "./chatSummaryRow";
import { gatherToolRuns, isToolRun } from "./chatTools";
import { toolRunRow } from "./chatToolRun";
import { element, glyph, loader, withMessageLang } from "./dom";
import { createHubWatch } from "./hubWatch";
import { t } from "./i18n";
import { listBack } from "./listBack";
import { chatItemNotice } from "./agentChatItemNotice";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatPending } from "./agentChatPendingWire";
import type { AllowRefusals } from "./allowRefusals";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import type { AgentChatAction, AgentChatActionAnswer, AgentChatTimelineAnswer, WatchNotice } from "./ipc";
import { newActionId } from "./actionId";
import { keepReadingCards } from "./requestCardsScroll";
import { createRequestPresses, type RequestPresses } from "./requestPress";
import { parseSkippedHooks } from "@/lib/agents/chat/skippedHooks";

export interface AgentChatViewOptions {
  readonly agentName?: string;
  readonly works?: () => true | LiveTurn | undefined;
  /** Read the newest rows, or those before `before`. */
  readonly fetch: (before?: number) => Promise<AgentChatTimelineAnswer>;
  /** `undefined`: the approval sheet did not pass, so nothing was sent. */
  readonly act: (action: AgentChatAction) => Promise<AgentChatActionAnswer | undefined>;
  /** The Allows this agent's computer refused, shared with its Needs you card. */
  readonly refusals: AllowRefusals;
  /** Which question about its changes in the cloud got Not now. */
  readonly cloudNotNow: CloudNotNow;
  /** What a code block's copy button calls. */
  readonly copyText: CopyText;
  /** Opens a page in the system browser, and says so when it can't. */
  readonly openLink: (url: string) => void;
  /** When the usage limit that stopped the agent resets, as its computer's
   * listing says it now (#4588). */
  readonly limitResetsAtMs?: () => number | undefined;
  /** Whether Dure goes on by itself after the latest failure, a fault that
   * passes, as its computer's listing says it now (#4529): `goesOn` once it
   * listed the wait. */
  readonly repairs?: () => { readonly goesOn?: GoesOn } | undefined;
  /** Optional destructive removal action offered beside recovery actions on failed turns. */
  readonly onRemove?: () => void;
  /** What stands where the composer stands, for an agent that ended: the
   * conversation is read, and the agent is asked for nothing. */
  readonly closed?: HTMLElement;
  /**
   * Be told when the conversation changes (`ipc.hubAgentChatWatch`): resolves
   * with the function that stops the watch. Absent where the computer cannot
   * tell; the chat then only asks on its interval.
   */
  readonly watch?: (onNotice: (notice: WatchNotice) => void) => Promise<() => void>;
  readonly activePollMs?: number;
  readonly idlePollMs?: number;
  /** The first wait before watching again (`rewatchDelay`). */
  readonly rewatchMs?: number;
  /** Names each press (`actionId.newActionId`). */
  readonly actionId?: () => string;
}

export interface AgentChatController {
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

/** The line of a delivery that could not be confirmed, from what the backend wrote. */
function unconfirmedText(written: string): string {
  const key = unconfirmedKey(written);
  return key ? t(key) : written;
}

/** How one item draws. `failure`: the turn it ends failed, and the computer
 * said why. `unconfirmed`: it is a message nobody knows reached the agent, and
 * what the computer wrote about that. */
interface ItemRowContext {
  readonly compacting?: string;
  readonly copyText: CopyText;
  readonly opened: Set<string>;
  readonly failure?: FailureLook;
  readonly presses: RequestPresses;
  readonly unconfirmed?: string;
  readonly recover: (recovery: AgentChatRecovery) => void;
  readonly onRemove?: () => void;
  /** Whether to bring its changes out of the cloud, while that is open. */
  readonly question?: CloudQuestion;
}

/** A person's message, or one of theirs that waits: their words with the files
 * they attached by name (`splitPromptAttachments`), as a terminal agent's chat
 * draws them. */
function personRow(text: string, truncated: boolean, copyText: CopyText): HTMLElement {
  const { body, attachments, replyTo } = splitPromptAttachments(text);
  return messageRow("user", body, truncated, copyText, undefined, attachedFiles(attachments), replyTo);
}

function itemRow(item: AgentChatItem, context: ItemRowContext): LogRow | undefined {
  const { copyText, opened, failure, presses, unconfirmed, recover, onRemove } = context;
  const heldCaption = item.kind === "message" && item.held ? context.compacting ?? t("agentChat.held") : undefined;
  const { question } = context;
  const row = (draw: () => HTMLElement): LogRow => ({
    key: JSON.stringify([item, failure, unconfirmed, heldCaption, question]),
    draw,
  });
  switch (item.kind) {
    case "message": {
      if (item.text.trim() === "") return undefined;
      // Dure's notice reads as the desktop draws it; one this phone can't
      // read, as the message it is.
      const notice = item.role === "user" ? chatItemNotice(item.notice) : undefined;
      return row(() => {
        const message = notice
          ? noticeRow(
              notice,
              { markdown: item.text, truncated: item.truncated === true },
              copyText,
              opened,
              `notice:${item.sequence}`,
            )
          : item.role === "user"
            ? personRow(item.text, item.truncated === true, copyText)
            : messageRow(item.role, item.text, item.truncated === true, copyText);
        if (unconfirmed !== undefined) {
          return withMeta(message, element("span", "chat__meta-text", unconfirmedText(unconfirmed)));
        }
        // The agent has it but has not taken it up: it keeps its place.
        return heldCaption ? queuedLook(message, heldCaption) : message;
      });
    }
    case "status":
      return row(() =>
        failure ? failedTurnRow(failure, presses, recover, onRemove) : element("p", "agent-chat__status-row", t(statusKey(item.state))),
      );
    case "error":
      return row(() =>
        // Here only while its message is not (`shownItems`).
        unconfirmedMessage(item) !== undefined
          ? element("p", "agent-chat__status-row", unconfirmedText(item.message))
          : element("p", "agent-chat__error-row", detailText(turnErrorDetail(item))),
      );
    case "conversation_summary":
      return row(() => summaryRow(item, copyText, opened, String(item.sequence)));
    case "skipped_hooks": {
      const skipped = parseSkippedHooks({ count: item.count, hooks: item.hooks ?? [] });
      return skipped && row(() => skippedHooksRow(skipped, opened, `hooks:${item.sequence}`));
    }
    case "cloud_changes":
      return knownPlace(item) ? row(() => cloudChangesRow(item, question, presses)) : undefined;
    default:
      return undefined;
  }
}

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
  /** The failure Try again was pressed on, until the timeline moves past it:
   * a read the computer answered before the message arrived still shows it. */
  let retried: number | undefined;
  /** The changes that the person had pushed, and that press's own ID: it stays
   * the same until an answer to it came, so a second press can't push twice. */
  let brought: { readonly sequence: number; readonly actionId: string; sent: boolean } | undefined;
  let interrupting = false;
  let answering: string | undefined;
  let loadingOlder = false;
  let fetching = false;
  let again = false;
  let visible = false;
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const watcher = options.watch
    ? createHubWatch({
        open: options.watch,
        changed: () => void refresh(),
        // Back to the active pace until a watch is taken again.
        ended: () => schedule(),
        rewatchMs: options.rewatchMs,
      })
    : undefined;
  /** Hold the watch while the chat is shown and usable. */
  const holdWatch = () => watcher?.hold(visible && !disposed && !fallback ? "conversation" : undefined);
  /** Per pending question card: chosen options and own words, by question. */
  const drafts = new Map<string, { selections: ReadonlySet<number>[]; others: string[] }>();
  /** The connectors whose page was opened from here, by request. */
  const opened = new Set<string>();
  const diffs = openedDiffs();

  const older = element("button", "agent-chat__older", t("agentChat.older"));
  older.type = "button";
  const cards = element("div", "agent-chat__cards");
  const stop = element("button", "agent-chat__stop", t("agentChat.stop"));
  stop.type = "button";
  const frame = createChatFrame({
    className: "agent-chat",
    top: older,
    aboveComposer: [cards],
    composerControls: [stop],
    closed: options.closed,
    refresh: () => void refresh(),
  });
  const { outgoing, status, note: composerNote, input, send, followEnd, fitInput } = frame;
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
  /** Whether the agent stands on a turn a usage limit stopped. */
  const stoppedAtLimit = () => !!timeline && lastTurnFailure(timeline)?.atLimit === true;
  const paintRows = (queuedHint: string, compacting?: string) => {
    older.hidden = timeline?.older == null;
    older.disabled = loadingOlder;
    // Only the failure the agent stands on: an earlier one's limit is not known.
    const resets = stoppedAtLimit() ? limitResetsText(options.limitResetsAtMs?.()) : undefined;
    const standing = timeline && standingFailure(timeline);
    const repairs = standing === undefined || options.closed ? undefined : options.repairs?.();
    const waiting = timeline && !options.closed && sending === undefined ? waitingChanges(timeline) : undefined;
    const asks = waiting && !options.cloudNotNow.is(waiting) && !(brought?.sent && brought.sequence === waiting.sequence)
      ? waiting
      : undefined;
    const drawn = JSON.stringify([
      timeline?.items,
      timeline?.live_text,
      timeline?.turn,
      timeline?.latest_failure,
      timeline?.queued,
      queuedHint,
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
    const failures = timeline ? turnFailures(timeline) : new Map<number, AgentChatTurnFailure>();
    const unconfirmed = unconfirmedMessages(timeline?.items ?? []);
    frame.keepPlace(() =>
      frame.showRows(
        gatherToolRuns(shownItems(timeline?.items ?? []), toolRunCall).flatMap((item) => {
          if (isToolRun(item)) return [toolRunRow(item, openedRows)];
          const sequence = item.kind === "status" ? item.sequence : undefined;
          const failed = sequence === undefined ? undefined : failures.get(sequence);
          // Nothing to offer while a message is on its way, or once it was
          // sent again from this failure.
          const quiet = sending !== undefined || sequence === retried;
          const row = itemRow(item, {
            compacting,
            copyText: options.copyText,
            opened: openedRows,
            failure: failed && failureLook(failed, {
              stands: sequence === standing,
              quiet,
              closed: options.closed !== undefined,
              repairs,
              resets: sequence === timeline?.latest_failure?.sequence ? resets : undefined,
            }),
            presses: goesOnPresses,
            unconfirmed: item.kind === "message" ? unconfirmed.get(item.client_message_id ?? "") : undefined,
            recover: (recovery) => {
              if (sequence !== undefined) recover(sequence, recovery);
            },
            ...(options.onRemove && !quiet ? { onRemove: options.onRemove } : {}),
            ...(asks && item.kind === "cloud_changes" && item.sequence === asks.sequence
              ? { question: { off: fallback !== undefined, bring: () => void bring(asks), notNow: () => {
                  options.cloudNotNow.keep(asks);
                  paint();
                } } }
              : {}),
          });
          return row ? [row] : [];
        }),
      ),
    );
    outgoing.replaceChildren();
    const live = timeline?.turn ? timeline.live_text?.trim() : undefined;
    if (live) {
      const row = messageRow("agent", live, false, options.copyText);
      row.classList.add("agent-chat__live");
      outgoing.append(row);
    }
    for (const [index, queued] of (timeline?.queued ?? []).entries()) {
      const queuedNotice = chatItemNotice(queued.notice);
      outgoing.append(
        queuedLook(
          queuedNotice
            ? queuedNoticeRow(queuedNotice, queued.preview, options.copyText, openedRows, `queued:${index}`)
            : personRow(queued.preview, false, options.copyText),
          compacting ?? t(queuedHint),
        ),
      );
    }
    if (sending !== undefined) {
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
  const paintStatus = (turn: true | LiveTurn | undefined) => {
    const parts: Node[] = [];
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
    } else if (wait) {
      parts.push(element("span", undefined, t(WAIT_TEXT[wait])));
    } else if (!timeline) {
      parts.push(loader(12), element("span", undefined, t("chat.loading")));
    } else if (typeof turn === "object" && turn.compactingSinceMs !== undefined) {
      parts.push(loader(12), workingWords(turn));
    } else if (timeline.turn) {
      // While the turn's own message is held, that message says so.
      if (agentChatResponding(timeline)) parts.push(loader(12), element("span", undefined, t("chat.status.working")));
    } else if (timeline.items.every((item) => item.kind === "skipped_hooks") && sending === undefined) {
      // Hooks that don't run are no conversation yet.
      parts.push(element("span", undefined, t("chat.empty")));
    }
    status.replaceChildren(...parts);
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

  const questionCard = (pending: AgentChatPending & { kind: "question" }) => {
    const draft = drafts.get(pending.request_id) ?? {
      selections: pending.questions.map(() => new Set<number>()),
      others: pending.questions.map(() => ""),
    };
    drafts.set(pending.request_id, draft);
    const card = element("div", "agent-chat__card");
    const submit = element("button", "pair-button pair-button--solid", t("agentChat.question.submit"));
    submit.type = "button";
    const ready = () => questionAnswers(pending.questions, draft.selections, draft.others);
    const refreshSubmit = presses.wire(
      submit,
      pending.request_id,
      () => answering !== undefined || ready() === undefined,
      () => {
        const answers = ready();
        if (!answers) return;
        void answer(pending, { kind: "question", answers });
      },
    );
    pending.questions.forEach((question, index) => {
      if (question.header) card.append(element("p", "agent-chat__card-hint", question.header));
      card.append(
        withMessageLang(element("p", "agent-chat__card-title", question.question), question.question),
      );
      const described = hasOptionDescriptions(question.options);
      const options = element(
        "div",
        described ? "agent-chat__options agent-chat__options--described" : "agent-chat__options",
      );
      question.options.forEach((option, optionIndex) => {
        const button = questionOptionButton(option, "agent-chat");
        const selected = draft.selections[index]?.has(optionIndex) === true;
        button.setAttribute("aria-pressed", String(selected));
        presses.wire(button, pending.request_id, () => false, () => {
          draft.selections[index] = choose(draft.selections[index], optionIndex, question.multi_select);
          for (const [other, node] of [...options.children].entries()) {
            node.setAttribute("aria-pressed", String(draft.selections[index]?.has(other) === true));
          }
          refreshSubmit();
        });
        options.append(button);
      });
      card.append(options);
      if (question.allow_other) {
        const other = element("input", "agent-chat__other");
        other.type = question.is_secret ? "password" : "text";
        other.placeholder = t("agentChat.question.other");
        other.value = draft.others[index] ?? "";
        other.addEventListener("input", () => {
          draft.others[index] = other.value;
          refreshSubmit();
        });
        card.append(other);
      }
    });
    const actions = element("div", "agent-chat__card-actions");
    actions.append(submit);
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
      if (request.kind === "question") return questionCard(request);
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
    paintComposer();
    followEnd();
  }

  const applyStep = (step: AgentChatStep) => {
    if (step.kind === "fallback") {
      wait = undefined;
      fallback = step.fallback;
      holdWatch();
    } else if (step.kind === "wait") {
      wait = step.wait;
    } else {
      wait = undefined;
      timeline = step.timeline;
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
    if (fetching) {
      again = true;
      return;
    }
    fetching = true;
    try {
      const answer = await options.fetch();
      silentCloses = 0;
      if (!disposed) applyStep(applyTimelineAnswer(timeline, answer));
    } catch (error) {
      const failed = timelineFailure(error, silentCloses);
      silentCloses = failed.silentCloses;
      if (!disposed) applyStep(failed.step);
    } finally {
      fetching = false;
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
    if (before == null || loadingOlder) return;
    loadingOlder = true;
    paint();
    try {
      const answer = await options.fetch(before);
      if (!disposed && timeline && answer.outcome === "timeline" && answer.timeline) {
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

  const giveBack = (text: string) => {
    input.value = input.value.trim() === "" ? text : `${text}\n${input.value}`;
  };

  function canSend(text: string): boolean {
    return sending === undefined && text.trim() !== "" && fallback === undefined;
  }

  /** Send `text` as the person's message: the composer's, or a failed turn's again. */
  const sendMessage = async (text: string, id = actionId()) => {
    let result: AgentChatActionAnswer | undefined;
    sending = text;
    notice = undefined;
    frame.pin();
    paint();
    try {
      result = await options.act({ kind: "send", actionId: id, text });
      if (disposed) return result;
      notice = result && actionNotice("send", result);
    } catch {
      if (disposed) return result;
      notice = actionError("send");
    } finally {
      sending = undefined;
    }
    return result;
  };
  /** The same, given back to the box where it did not go. */
  const sendWords = async (text: string) => {
    await sendMessage(text);
    if (disposed) return;
    if (notice?.giveBack) giveBack(text);
    paint();
    void refresh();
  };

  /** Ask the agent to push `changes`. Where that did not go, the question
   * stands again, so the box stays as the person left it. */
  async function bring(changes: NonNullable<ReturnType<typeof waitingChanges>>): Promise<void> {
    const text = pushMessage(changes);
    if (!canSend(text)) return;
    const press = brought?.sequence === changes.sequence
      ? brought
      : { sequence: changes.sequence, actionId: actionId(), sent: false };
    brought = press;
    const result = await sendMessage(text, press.actionId);
    if (disposed) return;
    if (result?.state === "done") press.sent = true;
    else if (result?.state === "refused") brought = undefined;
    paint();
    void refresh();
  }
  send.addEventListener("click", () => {
    const text = input.value;
    if (!canSend(text)) return;
    input.value = "";
    void sendWords(text);
  });
  input.addEventListener("input", () => {
    send.disabled = !canSend(input.value);
    fitInput();
  });

  /** Do what the failure at `sequence` offers. */
  function recover(sequence: number, recovery: AgentChatRecovery): void {
    if (recovery.kind === "retry" && canSend(recovery.text)) {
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
    listed() {
      paintMessages(true);
      followEnd();
    },
    mount(container) {
      frame.mount(container);
    },
    setVisible(next) {
      if (visible === next) return;
      visible = next;
      followStatus(visible);
      if (visible) {
        void refresh();
      } else {
        frame.release();
        resetQueueWait();
        if (timer !== undefined) clearTimeout(timer);
        timer = undefined;
      }
      holdWatch();
    },
    dispose() {
      disposed = true;
      followStatus(false);
      resetQueueWait();
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
      holdWatch();
    },
  };
}

/**
 * The screen of an agent that is its chat alone: a header and its chat,
 * nothing else (`chatOnlyScreen.ts`). There is no terminal tab — a chat-owned
 * agent has no terminal, and an ended agent's is gone.
 */
export function renderAgentChatScreen(
  model: {
    readonly title: string;
    readonly machine: string;
    /** What waits on the Work list its back opens (`waitingElsewhere`). */
    readonly waiting?: number;
  },
  actions: {
    readonly back: () => void;
    readonly chat: (container: HTMLElement) => void;
    /** Opens the agent's own session, from a conversation with it. */
    readonly work?: () => void;
  },
): HTMLElement {
  const screen = element("div", "session agent-chat-screen");
  const bar = element("header", "session__header session__header--center");
  const back = listBack(actions.back, model.waiting);
  const heading = element("div", "session__heading");
  heading.append(element("h1", "session__title", model.title));
  if (model.machine) heading.append(element("p", "agent-chat-screen__machine", model.machine));
  const icons = element("div", "session__icons");
  if (actions.work) {
    const work = element("button", "icon-tap");
    work.type = "button";
    work.setAttribute("aria-label", t("talk.work"));
    work.append(glyph(iconArrowUpRight, 20));
    work.addEventListener("click", actions.work);
    icons.append(work);
  }
  bar.append(back, heading, icons);
  const body = element("div", "session__chat");
  actions.chat(body);
  screen.append(bar, body);
  return screen;
}
