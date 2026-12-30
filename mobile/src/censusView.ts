/**
 * Home: the Work list (#3089), every conversation with an agent on every
 * paired computer, with Search over it and Settings and + under the thumb.
 * Below 840px it stands as a drawer over the conversation it was opened from
 * (`app.ts`); wider, it is the sidebar beside it.
 */

import type { WorkListChoices } from "@/lib/work/workSections";
import type { CensusFailure, CensusRow } from "./census";
import { quietNotice } from "./hubQuiet";
import type { UnreadHubs } from "./hubs";
import type { HubLayout } from "./ipc";
import type { HubSessions, UnifiedRow, UnifiedSource } from "./allSessions";
import type { HeldAccounts } from "./hostAccounts";
import type { Arrangements } from "./hostArrangement";
import iconDureMark from "./assets/icon-dure-mark.svg";
import { element, fadeWhileScrollable, glyph, loader } from "./dom";
import { t } from "./i18n";
import { silentComputers } from "./homeProjection";
import { renderSilentComputerNotice } from "./homeSessionRow";
import { type PhoneUpdateActions, renderPhoneUpdateLine } from "./phoneUpdateView";
import type { HomeAskAnswers } from "./homeAsk";
import type { FolderCard } from "./homeFolderQuestion";
import type { KeyAskCard } from "./homeKeyAsk";
import type { AgentChatLastFailure } from "./agentChat";
import type { ChatRequestAnswer } from "./agentChatPending";
import type { AgentChatAnswer, AgentChatPending } from "./agentChatPendingWire";
import type { ApprovalAnswer } from "./chat";
import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import type { RecentListRow, RecentSource } from "@/lib/team/recentConversations";
import type { NeedsYouCard } from "./homeProjection";
import { loadWorkFolds, saveWorkFold } from "./workFolds";
import type { createWorkMessageSearch, WorkMatches } from "./workMessageSearch";
import { namesOnSeveralComputers, projectWork, type WorkSearch, workItems } from "./workList";
import {
  type CurrentConversation,
  renderScopes,
  renderSearchBar,
  renderSearchResults,
  renderWorkFoot,
  renderWorkList,
  type WorkFootModel,
  type WorkRowGestures,
  type WorkRowsModel,
} from "./workListView";
import { placeWaits, renderComputerAsks, waitShown } from "./workWaits";
import type { PendingPhoneQueueUndo, PhoneQueuedEntry } from "./workQueue";
import { renderWorkQueueBand } from "./workQueueView";
import type { UnfinishedChoices } from "./unfinishedChoices";

export interface CensusModel {
  /**
   * The session this phone is attaching to right now, if any. Its row shows the
   * loader in place of its mark — the row is the only place the tap can be
   * acknowledged, and attaching crosses a network.
   */
  readonly opening?: string;
  /** The conversation the list stands over, which its row shows open. */
  readonly current?: CurrentConversation;
  /** What the SSH census returned. */
  readonly census: readonly CensusRow[];
  /** What the computers this phone has paired with returned. */
  readonly hubs: readonly HubSessions[];
  /** Which full Host's own hub holds each source's account (`heldAccounts`). */
  readonly held?: HeldAccounts;
  /** The pin and project each row on a Host's account was last given in a
   *  computer's sidebar (`hostArrangement.ts`). */
  readonly arranged?: Arrangements;
  /** Every layout this phone remembers, merged into one. */
  readonly layout: HubLayout;
  readonly failures: readonly CensusFailure[];
  /** A census is in flight. */
  readonly busy: boolean;
  /**
   * What to write when nothing is listed, already translated.
   *
   * Decided by the caller because the distinction it carries — nobody asked
   * yet, no server answered, every server answered and there is nothing — is
   * about the census, and `census.ts` is where that judgement already lives.
   */
  readonly emptyMessage: string;
  /** The paired computers whose sessions are not listed (`unreadHubs`). */
  readonly unread?: Pick<UnreadHubs, "awaiting" | "outdated" | "quiet">;
  /** This phone's answers to the rows' approvals, by `needsYouKey`. */
  readonly approvalAnswers?: Readonly<Record<string, ApprovalAnswer>>;
  /** Pending requests read for waiting chat-owned agents, by `HomeRow.row.key`. */
  readonly chatPending?: Readonly<Record<string, readonly AgentChatPending[]>>;
  /** What chat-owned agents in error stopped on, by `HomeRow.row.key`. */
  readonly chatFailures?: Readonly<Record<string, AgentChatLastFailure | "running" | null>>;
  /** This phone's answers to chat-owned agent requests, by `needsYouKey`. */
  readonly chatAnswers?: Readonly<Record<string, ChatRequestAnswer>>;
  /** Locally dismissed unfinished-agent episodes ("It's fine", #4859). */
  readonly unfinishedChoices?: Pick<UnfinishedChoices, "isDismissed">;
  /** Home's answers to server keys, each under its card (`keyAskKey`). */
  readonly keyAnswers?: HomeAskAnswers;
  /** The same for folders an agent waits to start in (`folderCardKey`). */
  readonly folderAnswers?: HomeAskAnswers;
  /** What each computer's agents said to the person (`personalInbox.ts`). */
  readonly said?: readonly RecentSource[];
  readonly notSent?: ReadonlySet<string>;
  readonly choices?: WorkListChoices;
  /** A conversation the person just started with New (`homeListing.started`):
   * it leads the Work list's unpinned rows until another New is sent. */
  readonly firstTalk?: string;
  /** Search, while it is open: the words typed and the quick scope. */
  readonly search?: WorkSearch;
  readonly messages?: Pick<ReturnType<typeof createWorkMessageSearch>, "look" | "stop">;
  /** The computers this phone paired with, how many of them answer now, and
   * the name of what doesn't when it is one thing (`footComputers`). Without
   * it, those that listed their sessions. */
  readonly computers?: WorkFootModel["computers"];
  /** Waiting new-agent starts across paired computers (`workQueue.ts`). */
  readonly queued?: readonly PhoneQueuedEntry[];
  /** Failed Undo actions waiting for retry or dismissal. */
  readonly pendingQueueUndos?: readonly PendingPhoneQueueUndo[];
}

export interface CensusActions extends PhoneUpdateActions, WorkRowGestures {
  readonly openFailedStart?: (key: string) => void;
  readonly openQueued?: (key: string) => void;
  readonly retryQueueUndo?: (id: string) => void;
  readonly discardQueueUndo?: (id: string) => void;
  readonly finishAt?: (deadline: number | undefined) => void;
  /** Opens the conversation with an agent that said something. */
  readonly openTalk?: (talk: RecentListRow) => void;
  readonly open: (source: UnifiedSource) => void;
  /** Opens the agent on its terminal, also when it would open on its chat. */
  readonly openTerminal?: (source: UnifiedSource) => void;
  readonly pair: () => void;
  readonly settings: () => void;
  /** The computers sheet the foot's computers entry opens. */
  readonly computers?: () => void;
  /** New, which the foot's + opens. */
  readonly startNew?: () => void;
  /**
   * Ask every computer again.
   *
   * No longer a button on this screen — 3096:86209 has no freshness line to
   * hang one on. It is what the pull gesture calls, and what a stalled group's
   * 다시 시도 calls: both are the same census, because there is only one.
   */
  readonly refresh: () => void;
  /**
   * Show a row's session details without attaching: where the row of an agent
   * that exited leads, which cannot be opened.
   */
  readonly info?: (row: UnifiedRow) => void;
  /** Answer a row's approval on its computer, past the approval sheet. */
  readonly answerApproval?: (card: NeedsYouCard, choice: AgentApprovalChoice) => void;
  /** Pick an option of a row's question, by its label, the same way (#2011). */
  readonly answerQuestion?: (card: NeedsYouCard, option: string) => void;
  /** Answer a chat-owned agent's pending request in place (#2471). */
  readonly answerChat?: (card: NeedsYouCard, requestId: string, answer: AgentChatAnswer) => void;
  /** Accept or decline a server key on its computer, past the owner check. */
  readonly answerKey?: (card: KeyAskCard, accept: boolean) => void;
  /** Trust a folder or end the start that waits for it, as for a key. */
  readonly answerFolder?: (card: FolderCard, trust: boolean) => void;
  /** Search opened, closed, or took another scope. */
  readonly search?: (search: WorkSearch | undefined) => void;
  /** The words in Search changed: kept without a redraw. */
  readonly typed?: (search: WorkSearch) => void;
  readonly redrawResults?: (draw: () => void) => void;
}

/**
 * The strip the pull gesture opens, and the only thing it draws.
 *
 * Zero-height until a finger pulls it (`pullToRefresh.ts` writes the height),
 * then held open by the census it started. It carries the loader rather than an
 * arrow because the loader is already what this app means by "crossing a
 * network", and a second vocabulary for the same wait would be one to learn.
 *
 * # Why there is a button inside it
 *
 * A drag is not an affordance everyone has. VoiceOver claims one-finger drags
 * for its own navigation, so a person using it would have no way at all to
 * re-ask — and the freshness button this replaced was reachable by anything
 * that could focus. The control is off-screen rather than hidden: `display:
 * none` and `visibility: hidden` both take it away from the screen reader too,
 * which would be drawing nothing and calling it accessible.
 */
function pullStrip(model: CensusModel, actions: CensusActions): HTMLElement {
  const strip = element(
    "div",
    model.busy ? "home__pull home__pull--busy" : "home__pull",
  );
  if (model.busy) {
    strip.append(loader(16));
  } else {
    // A bare mark while the finger is down. Not the loader: `loader()` carries
    // `role="status"` and the words "연결 중…", and a settled home screen that
    // keeps one in a zero-height box announces a wait that is not happening.
    strip.append(element("span", "home__pull-mark"));
  }

  const again = element("button", "home__refresh", t("다시 확인"));
  again.type = "button";
  again.disabled = model.busy;
  again.addEventListener("click", actions.refresh);
  strip.append(again);
  return strip;
}


export function renderHomeScreen(model: CensusModel, actions: CensusActions, now = Date.now()): HTMLElement {
  const screen = element("section", "home work");
  const projected = projectWork(model, { first: model.firstTalk, now });
  const { list } = projected;
  const search = model.search;
  actions.finishAt?.(search ? undefined : list.nextFinish);
  const searching = {
    search: (next: WorkSearch | undefined) => actions.search?.(next),
    typed: (next: WorkSearch) => actions.typed?.(next),
  };
  const rowsModel: WorkRowsModel = {
    list,
    now,
    approvalAnswers: model.approvalAnswers ?? {},
    chatAnswers: model.chatAnswers ?? {},
    ...(model.opening ? { opening: model.opening } : {}),
    ...(model.current ? { current: model.current } : {}),
    shared: namesOnSeveralComputers(list),
    folded: loadWorkFolds(),
  };
  const body = element("div", "home__body");
  // Search draws its results in place as the words change: a redraw of the
  // screen would close the keyboard.
  const results = element("div", "work-results");
  const drawResults = (query: string): void => {
    if (!search) return;
    const next = { ...search, query };
    const show = (found?: WorkMatches) => {
      const draw = () => results.replaceChildren(...renderSearchResults(next, rowsModel, actions, found, model.queued));
      if (results.isConnected && actions.redrawResults) actions.redrawResults(draw);
      else draw();
    };
    if (model.messages) model.messages.look(next, show);
    else show();
  };
  if (!search) model.messages?.stop();
  screen.append(renderSearchBar(search, searching, (query) => {
    drawResults(query);
    body.scrollTop = 0;
  }));
  if (search) screen.append(renderScopes(list, search, searching, model.queued));
  // Rows that scroll under the bar fade at the edge rather than being cut,
  // and the foot fades while there is more (`fadeWhileScrollable`).
  fadeWhileScrollable(body, { start: "scroll-fade--start", end: "scroll-fade--end" }, "y");
  body.append(pullStrip(model, actions));
  // A computer that sends no agent's state is said once, above the rows,
  // and its rows keep their mark.
  for (const computer of silentComputers(projected.rows)) body.append(renderSilentComputerNotice(computer));
  // Then the paired computers that have features this version can't show:
  // it is about this phone, not about these rows.
  const update = renderPhoneUpdateLine(model.hubs, model.unread?.outdated ?? [], actions);
  if (update) body.append(update);
  const computerAsks = {
    keys: { cards: projected.keys, answers: model.keyAnswers ?? {} },
    folders: { cards: projected.folders, answers: model.folderAnswers ?? {} },
  };
  const waiting = (of: "card" | "asksLead") =>
    workItems(list).flatMap(({ [of]: card }) =>
      card && waitShown(card, rowsModel.approvalAnswers, rowsModel.chatAnswers) ? [card] : [],
    );
  placeWaits(waiting("card"), computerAsks, waiting("asksLead"));
  const asks = renderComputerAsks(computerAsks, actions);
  if (asks.length) {
    const held = element("ul", "work-rows");
    held.dataset.list = "keys";
    held.append(...asks);
    body.append(held);
  }
  if (search) {
    drawResults(search.query);
    body.append(results);
  } else {
    body.append(
      ...renderWorkQueueBand(
        {
          entries: model.queued ?? [],
          pendingUndos: model.pendingQueueUndos,
          now,
          folded: rowsModel.folded,
        },
        {
          open: (key) => actions.openQueued?.(key),
          fold: saveWorkFold,
          retryUndo: actions.retryQueueUndo,
          discardUndo: actions.discardQueueUndo,
        },
      ),
      ...renderWorkList(rowsModel, { ...actions, fold: saveWorkFold }),
    );
  }
  const listed =
    workItems(list).length +
    (model.queued?.length ?? 0) +
    (model.pendingQueueUndos?.length ?? 0);
  if (!search && listed === 0) {
    const unread = !model.census.length && model.hubs.every((hub) => hub.sessions.length === 0);
    // Sessions on a computer this version can't read may be running. With no
    // other computer, an agent started there wouldn't show either.
    const outdated = new Set(model.unread?.outdated.map((hub) => hub.hubId));
    const unreadable = unread && outdated.size > 0;
    const startable = !unreadable || model.hubs.some((hub) => !outdated.has(hub.hubId));
    const quiet = model.unread?.quiet;
    const allQuiet = unread && quiet !== undefined && model.hubs.every((hub) => !hub.reachable);
    body.append(
      allQuiet
        ? quietBody(quiet, now)
        : unread && model.unread?.awaiting.length
          ? awaitingBody(model, model.unread.awaiting)
          : emptyBody(model, unreadable ? t("home.phoneUpdate.empty") : undefined, startable),
    );
  }
  screen.append(body);
  if (!search) {
    const computers = model.computers ?? {
      paired: model.hubs.length,
      connected: model.hubs.filter((hub) => hub.reachable).length,
    };
    screen.append(
      renderWorkFoot(
        { computers },
        { settings: actions.settings, computers: () => actions.computers?.(), startNew: () => actions.startNew?.() },
      ),
    );
  }
  return screen;
}

/**
 * Nothing to list. Figma 3096:86335.
 *
 * The mockup writes one sentence — "mac-studio.local에 연결됨." — and that
 * sentence asserts three things at once: a computer is paired, it answered, and
 * it reported no sessions. This screen reaches five different empty states, and
 * only one of them is that. So the mockup's *layout* is used for all five and
 * the first line comes from whichever fact is actually true:
 *
 * - a paired computer has not listed its sessions yet → not this screen but
 *   `awaitingBody`: there may be sessions, and the app is still asking;
 * - a computer lists them in a format this version can't read → that they
 *   appear once the phone is updated, under the line that says why
 *   (`phoneUpdate.ts`): there may be sessions;
 * - a computer answered, nothing failed, and it has nothing running → the
 *   mockup's sentence, with that computer's own name;
 * - anything else → the sentence `census.ts` already decided, which knows the
 *   difference between not having asked, having no server, and no server
 *   answering. Painting "연결됨" over a census that failed would be the screen
 *   claiming a success it did not have.
 *
 * The second line points at the foot's +, which every home screen that gets
 * this far draws. It is left out (`startable`) only where every
 * paired computer lists in a format this version can't read: an agent started
 * there would not show either.
 */
function emptyBody(
  model: CensusModel,
  note: string | undefined,
  startable: boolean,
): HTMLElement {
  const block = element("div", "home__empty");
  // The Dure mark, not `loader()`. This screen has finished asking; a spinner
  // here would say it is still fetching the list it just finished fetching.
  block.append(glyph(iconDureMark, 36, "home__empty-mark"));

  // "세션 없음" is true in four of the five states. In the fifth the sessions
  // are alive and merely unplaced, and "no sessions" would read as every agent
  // having died — so that one says what it means instead.
  block.append(
    element("p", "home__empty-title", note === undefined ? t("세션 없음") : t("표시할 세션 없음")),
  );

  const body = element("p", "home__empty-body");
  const connected = note === undefined ? soleReachableHub(model) : undefined;
  body.append(
    element(
      "span",
      undefined,
      connected === undefined
        ? (note ?? (model.failures.length > 0 ? t("연결하지 못했습니다") : model.emptyMessage))
        : t("{hub}에 연결됨.", { hub: connected }),
    ),
  );
  if (startable) {
    body.append(element("br"));
    body.append(element("span", undefined, t("+를 눌러 에이전트를 시작하세요.")));
  }
  block.append(body);
  return block;
}

/**
 * Nothing to list, and every computer Home waits for has gone quiet (#2537):
 * no loader, while the phone goes on asking so the list comes back with the
 * first answer.
 */
function quietBody(
  quiet: NonNullable<UnreadHubs["quiet"]>,
  nowMs: number,
): HTMLElement {
  const block = element("div", "home__empty");
  const title =
    quiet.computers.length === 1
      ? t("home.quiet.one", { computer: quiet.computers[0] })
      : t("home.quiet.many", { count: quiet.computers.length });
  const body = element("p", "home__empty-body");
  body.append(
    quietNotice(quiet.sinceMs, nowMs),
    element("br"),
    t("home.quiet.forgetHint"),
  );
  block.append(glyph(iconDureMark, 36, "home__empty-mark"), element("p", "home__empty-title", title), body);
  return block;
}

/**
 * Nothing to list, and `computers` have not answered yet.
 *
 * The loader, where the empty screen has the mark: the census asks them again
 * every two seconds for as long as Home is up. "+" starts an agent on a
 * computer that answers, so it is named only where one has.
 */
function awaitingBody(model: CensusModel, computers: readonly string[]): HTMLElement {
  const block = element("div", "home__empty");
  const title =
    computers.length === 1
      ? t("home.awaiting.one", { computer: computers[0] })
      : t("home.awaiting.many", { count: computers.length });
  const connected = soleReachableHub(model);
  const body = element("p", "home__empty-body");
  if (connected === undefined) body.append(t("home.awaiting.body"));
  else {
    body.append(
      t("{hub}에 연결됨.", { hub: connected }),
      element("br"),
      t("+를 눌러 에이전트를 시작하세요."),
    );
  }
  block.append(loader(20), element("p", "home__empty-title", title), body);
  return block;
}

/**
 * The one computer whose name can stand in "…에 연결됨", or nothing.
 *
 * Requires exactly one reachable computer and a census that lost nobody. With
 * two, naming one of them hides the other; with a failure outstanding, the
 * sentence would claim the whole census succeeded.
 */
function soleReachableHub(model: CensusModel): string | undefined {
  if (model.failures.length > 0) return undefined;
  const reachable = model.hubs.filter((hub) => hub.reachable);
  if (reachable.length !== 1) return undefined;
  const label = reachable[0].hubLabel.trim();
  return label.length > 0 ? label : undefined;
}
