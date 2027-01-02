/**
 * The session screens that are a chat and nothing else, and the one chat
 * such a screen keeps: a chat-owned agent's (#562), which has no terminal,
 * an ended agent's last conversation, read only (#844), whose terminal
 * is gone, and the conversation with an agent that said something to the
 * person (#2824). All open without attaching anything, and stand on one
 * screen: a header over the chat (`createAgentChatPage`). Which rows open
 * on one of the first two is `chat.opensChatOnly`.
 */

import { isFailedDisplayState } from "@/lib/agents/agentStateModel";
import { providerShutdown } from "@/lib/agents/providerCatalog";
import { presentedDisplayState } from "@/lib/hub/catalogDisplayState";
import { readHostReply } from "@/lib/team/client/contract";
import { MESSAGES_REPLACE, messageFeatures } from "@/lib/team/client/messageFeatures";
import { recentKey } from "@/lib/team/recentConversations";
import { parseSessionUnfinished } from "@/lib/work/unfinishedCopy";
import { newActionId } from "./actionId";
import { AGENT_CHAT_PAGE } from "./agentChat";
import { createAgentChatPage } from "./agentChatScreen";
import { createAgentChatView } from "./agentChatView";
import type { RemovableAgent } from "./agentRemove";
import { cloudAnswers } from "./cloudChanges";
import { currentRowKey, type hubSessionOrigin } from "./allSessions";
import { failureRowText, listedTurnFailure, recoveryText } from "./agentRowText";
import { allowRefusals } from "./allowRefusals";
import { goesOn } from "./goesOn";
import { faultWait, homeRows, restsAfterFailure } from "./homeProjection";
import { sendChatAction } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { CHAT_TRANSCRIPT_LIMIT, chatForReading, restingAgentId, resumableAgentId } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import { closedLine, createEndedChatView } from "./endedChatView";
import { type agentWay, launchOf } from "./homeListing";
import { resumeAction, resumeProblemText, resumeSessionOnly, type ResumeNavigation } from "./sessionResume";
import { createRequestPresses } from "./requestPress";
import type { GoOnFailure, GoOnIds } from "./unfinishedChoices";
import { presentationAllowsUnfinished, renderUnfinishedCard } from "./unfinishedNotice";

const sessionUnfinishedPresses = createRequestPresses();

/** Opens the agent's personal conversation on `placeId` and posts the
 * continuation message with stable `clientId` so Go on from an ended/resting
 * transcript wakes and continues the agent idempotently (#4859). */
async function postGoOnToPlace(
  placeId: string,
  agentId: string,
  clientId: string,
): Promise<GoOnFailure | undefined> {
  try {
    const openAns = await personalCommands.hubPersonalCommand(placeId, { do: "open", agentId });
    const opened = readPersonal(openAns, ({ conversation }) => ({ conversation }));
    if ("refused" in opened) {
      const unsure = UNSURE.has(opened.refused.reason);
      return {
        failed:
          opened.refused.reason === "computer.agent_unknown"
            ? t("agentChat.refused.agentNotFound")
            : t("agentChat.refused.unavailable"),
        clearPostId: unsure ? false : "if_not_unsure",
      };
    }
    if (typeof opened.conversation !== "string" || !opened.conversation) {
      return { failed: t("agentChat.refused.unavailable"), clearPostId: "if_not_unsure" };
    }
    const postAns = await personalCommands.hubPersonalCommand(placeId, {
      do: "post",
      conversation: opened.conversation,
      body: t("agents.chat.recovery.goOnMessage"),
      clientId,
    });
    const posted = readPersonal(postAns, (document) => readHostReply(document.reply));
    if ("refused" in posted) {
      const unsure = UNSURE.has(posted.refused.reason);
      return {
        failed: t("agentChat.refused.unavailable"),
        clearPostId: unsure ? false : "if_not_unsure",
        postUnsure: unsure,
      };
    }
    return undefined;
  } catch {
    return { failed: t("agentChat.notReached"), clearPostId: false, postUnsure: true };
  }
}
import { currentLanguage, t } from "./i18n";
import { type HubProbeSession, ipc } from "./ipc";
import { type OpenProblem, type PersonalTalk, personalCommands, readPersonal, talkAgent, UNSURE } from "./personalCommands";
import type { PlaceReach } from "./personalInbox";
import { keepDraft, keepTalk, keptDraft, keptTalk, putBack, type ReplyKey, type Unsent } from "./personalKept";
import { isServer, placeOf, writablePlace } from "./personalPlaces";
import { sessionRestingSince } from "./sessionRows";
import { type RemoteSession, sessionTitle } from "./sessions";
import { type TalkAskApp, talkAgentRow, talkAskCard } from "./talkAsk";
import { createTalkCloud } from "./talkCloud";
import { seenPictures } from "./talkFiles";
import type { QuestionDraft } from "./talkQuestion";
import type { SuggestionDraft } from "./talkSuggestions";
import { secretPort } from "./secretCards";
import { createTalkView } from "./talkView";
import type { TalkController } from "./talkViewOptions";

/** The computer's row a chat-only screen opened from. */
interface SessionChat {
  readonly source: ReturnType<typeof hubSessionOrigin>;
  readonly session: RemoteSession & Partial<HubProbeSession>;
}

/** The conversation one opened on (`homeTalks.ts`). */
interface TalkChat {
  readonly talk: PersonalTalk;
}

type ChatOnlyScreen = SessionChat | TalkChat;

interface ChatOnlyController {
  hasDraft?(key?: ReplyKey): boolean;
  restoreReply?: () => void;
  /** Follows what home lists: a resting transcript whether its computer is there, a
   * conversation what its agent asks, whether it works and what its last turn failed on,
   * a Chat agent's chat when the limit that stopped it resets, or when it goes on by itself. */
  listed?(): void;
  giveFirst?(): void;
  mount(container: HTMLElement): void;
  setVisible(visible: boolean): void;
  /** Its computer told of a change in what agents said to the person. */
  told?(): void;
  /** What its agent asks the person may have changed. */
  asked?(): void;
  /** Whether the agent of its conversation works now. */
  agentWorks?: TalkController["agentWorks"];
  /** Settles once what it sends went, or didn't. None: nothing is on its way. */
  sent?(): Promise<void> | undefined;
  dispose(): void;
}

/** What the person did on questions and suggestions while the app runs. */
const talkDrafts = new Map<string, { questionDrafts: Map<number, QuestionDraft>; suggestions: SuggestionDraft }>();

function pageInFront(deps: ChatOnlyDeps): boolean {
  return deps.inFront ? deps.inFront() : typeof document === "undefined" || document.visibilityState === "visible";
}

function talkOf(talk: PersonalTalk, deps: ChatOnlyDeps): ChatOnlyController {
  const { source, row } = talk;
  const agentId = talkAgent(row)?.agentId;
  const asks = deps.asks;
  const { hubId } = placeOf(source.id);
  const listed = () => asks?.listing().hubs.find((each) => each.hubId === hubId);
  const drafts = talkDrafts.get(talk.key) ?? { questionDrafts: new Map<number, QuestionDraft>(), suggestions: {} };
  talkDrafts.set(talk.key, drafts);
  let shown = false;
  const cloud = asks && createTalkCloud({
    agent: () => talkAgentRow(asks.listing(), talk.key),
    read: (id, target, before, limit) => ipc.hubAgentChatTimeline(id, target, before, limit, shown && pageInFront(deps)),
    post: (body, clientId) => view.post(body, clientId),
    changed: () => view.asked(),
    storage: localStorage,
  });
  const view = createTalkView({
    row, match: talk.match,
    computer: source.label,
    terminal: () => {
      if (!agentId || !asks || !deps.place?.(source.id)?.reachable) return undefined;
      const terminal = deps.agent(agentId, source.id).terminal;
      return terminal && (() => asks.open(terminal, "terminal"));
    },
    files: !isServer(source.id),
    secrets: secretPort(talk, () => asks?.listing().hubs ?? []),
    // This computer's app passes no answer to a server's question on yet
    // (`server_workspace.rs`, #2825). A computer is answered once its listing
    // says it takes them, and not before it listed.
    unanswered: () => {
      if (isServer(source.id)) return { why: "talk.question.server" };
      const hub = listed();
      if (!hub) return {};
      return hub.personalAnswers ? undefined : { why: "talk.question.update" };
    },
    ...drafts,
    reads: () => messageFeatures(listed()?.messagesReplaceV1 ? [MESSAGES_REPLACE] : []).reads,
    launch: launchOf(talk.key),
    query: (query) => personalCommands.hubPersonalQuery(source.id, query),
    command: (command) => personalCommands.hubPersonalCommand(source.id, command),
    kept: keptTalk(localStorage, source.id, row.conversation),
    keep: (kept) => keepTalk(localStorage, source.id, row.conversation, kept),
    draft: {
      read: () => keptDraft(localStorage, source.id, row.conversation),
      write: (draft) => keepDraft(localStorage, source.id, row.conversation, draft, (id) => !!deps.place?.(id)),
    },
    copyText: deps.copyText,
    showFile: personalCommands.showReceivedFile,
    pictures: seenPictures,
    holdBack: deps.holdBack,
    // What the agent waits for comes before what Dure offers.
    ...(asks ? { asks: () => (asks.unfinishedChoices
      ? talkAskCard(deps.resume?.refresh && !asks.refreshHubs ? { ...asks, refreshHubs: deps.resume.refresh } : asks, talk, (body, clientId) => view.post(body, clientId))
      : talkAskCard(asks, talk)) ?? cloud?.card() } : {}),
  });
  return {
    ...view,
    setVisible(visible) {
      shown = visible;
      view.setVisible(visible);
    },
    asked() {
      cloud?.follow(shown && pageInFront(deps));
      view.asked();
    },
    dispose() {
      cloud?.dispose();
      view.dispose();
    },
    listed() {
      cloud?.follow(shown && pageInFront(deps));
      view.agentWorks(agentId ? deps.agent(agentId, source.id).works ?? false : false);
      view.listed();
    },
  };
}

/** A confirmed stop leads the place. A future reset already names the limit. */
export function limitedPlace(place: string, presentation: HubProbeSession["presentation"], nowMs: number): string {
  if (!presentation || !isFailedDisplayState(presentedDisplayState(presentation)) || presentation.continuesAtMs) return place;
  const stop = recoveryText({ limitResetsAtMs: presentation.limitResetsAtMs }, nowMs)
    ?? failureRowText(listedTurnFailure(presentation.turnFailure), presentation.atLimit === true);
  return `${stop} · ${place}`;
}

/** What home lists of a screen's computer. */
const hubNow = ({ source }: SessionChat, deps: ChatOnlyDeps) =>
  deps.asks?.listing().hubs.find(({ hubId }) => hubId === source.id);

/** Live session row from the computer's latest listing, falling back to what
 * the screen opened on until that computer lists. */
function sessionNow(screen: SessionChat, deps: ChatOnlyDeps): RemoteSession & Partial<HubProbeSession> {
  const { source, session } = screen;
  const hub = hubNow(screen, deps);
  if (!hub) return session;
  return hub.sessions.find((row) => row.session_id === session.session_id && row.box_id === source.boxId) ?? session;
}

/** What the agent's computer says of it now; what its screen opened on, until
 * home lists that computer. */
function presentationNow(screen: SessionChat, deps: ChatOnlyDeps): HubProbeSession["presentation"] {
  const { source, session } = screen;
  const hub = hubNow(screen, deps);
  if (!hub) return session.presentation;
  return hub.sessions.find((row) => row.session_id === session.session_id && row.box_id === source.boxId)?.presentation;
}

/** The active unfinished notice for a session-backed screen (`AgentChatView`
 * and `EndedChatView`), using `homeRows` as the single quiet-state owner so
 * `provider_exited`, sign-in failures, and `restingAfterFailure` always take
 * precedence (#4859). */
function activeSessionUnfinished(screen: SessionChat, deps: ChatOnlyDeps, fallbackAgentId: string | undefined) {
  const { source, session } = screen;
  const hub = hubNow(screen, deps);
  if (hub?.reachable === false) return undefined;
  const listing = deps.asks?.listing();
  const choices = deps.asks?.unfinishedChoices?.();
  if (listing) {
    const key = currentRowKey(listing, source, session.session_id);
    const view = homeRows(listing).rows.find(({ row }) => row.key === key);
    if (view) {
      const entry = view.unfinished;
      const agentId = view.agentId ?? fallbackAgentId;
      if (!entry || (agentId && choices?.isDismissed(source.id, agentId, entry.episode))) {
        return undefined;
      }
      if (
        !presentationAllowsUnfinished({
          reachable: view.row.source.reachable,
          displayState: view.displayState,
          hasNeed: view.need !== undefined,
          asksLead: view.asksLead !== undefined,
          switchingAccount: view.switchingAccount,
          heldPrompts: view.heldPrompts,
          terminalDialog: view.terminalDialog,
          continuesAtMs: view.continuesAtMs,
          recoveryFault: view.recoveryFault,
          restingAfterFailure: restsAfterFailure(view),
        })
      ) {
        return undefined;
      }
      return { entry, agentId };
    }
  }
  const live = sessionNow(screen, deps);
  const now = presentationNow(screen, deps);
  const entry = parseSessionUnfinished(now?.unfinished);
  if (!entry) return undefined;
  const agentId = now?.agentId ?? fallbackAgentId;
  if (agentId && choices?.isDismissed(source.id, agentId, entry.episode)) return undefined;
  const currentEpochFailure = live.failure != null && live.failure.terminal_epoch === live.terminal_epoch;
  if (
    !presentationAllowsUnfinished({
      reachable: true,
      displayState: now ? presentedDisplayState(now) : undefined,
      hasNeed: currentEpochFailure || now?.approval !== undefined || now?.question !== undefined,
      asksLead: now?.waitsForLead === true,
      switchingAccount: now?.switchingAccount === true,
      heldPrompts: now?.heldPrompts,
      terminalDialog: now?.terminalDialog === true,
      continuesAtMs: now?.continuesAtMs,
      recoveryFault: now?.recoveryFault,
      restingAfterFailure:
        now != null &&
        restsAfterFailure({ displayState: presentedDisplayState(now), restingSinceMs: now.restingSinceMs }),
    })
  ) {
    return undefined;
  }
  return { entry, agentId };
}

/** The same action from the end of the transcript or directly from Work. */
function restingWrite({ source, session }: SessionChat, deps: ChatOnlyDeps) {
  const listing = deps.asks?.listing();
  if (!listing) return undefined;
  const place = writablePlace(source.place, listing);
  const agentId = restingAgentId(session, !!place);
  const write = deps.write;
  if (!place || !agentId || !write) return undefined;
  const name = sessionTitle(session);
  const label = place.hubId === source.id ? source.label : place.label;
  return { name, open: () => write(place.id, agentId, { name, label }) };
}

/** Renders the shared quiet unfinished-agent bar for session-backed screens
 * (`AgentChatView` and `EndedChatView`) when reachable and idle (#4859). */
function sessionUnfinishedCard(
  screen: SessionChat,
  deps: ChatOnlyDeps,
  fallbackAgentId: string | undefined,
  runGoOn?: (ids: GoOnIds) => Promise<GoOnFailure | undefined>,
): HTMLElement | undefined {
  const active = activeSessionUnfinished(screen, deps, fallbackAgentId);
  if (!active) return undefined;
  const { entry, agentId } = active;
  const { source, session } = screen;
  const choices = deps.asks?.unfinishedChoices?.();
  const requestKey = JSON.stringify([source.id, agentId ?? session.session_id, entry.episode]);
  return renderUnfinishedCard({
    entry,
    requestKey,
    presses: sessionUnfinishedPresses,
    dismissState: agentId ? choices?.dismissState(source.id, agentId, entry.episode) : undefined,
    onDismiss:
      entry.dismissable && choices && agentId
        ? () => void choices.dismiss(source.id, agentId, entry.episode)
        : undefined,
    goOnState: choices?.goOnState(requestKey),
    onGoOn: runGoOn
      ? () => {
          if (choices) void choices.runGoOn(requestKey, runGoOn);
          else void runGoOn({ resumeId: newActionId(), postId: newActionId() });
        }
      : undefined,
  });
}

/** The chat a chat-only screen shows, made for its row. */
function chatOf(screen: ChatOnlyScreen, deps: ChatOnlyDeps, shutdown?: string): ChatOnlyController {
  if ("talk" in screen) return talkOf(screen.talk, deps);
  const { source, session } = screen;
  const offers = session;
  if (offers.agent_chat === true) {
    const target = { boxId: source.boxId, agentId: session.session_id };
    const terminalEpoch = session.terminal_epoch;
    const removable = offers.presentation?.removable === true;
    const onRemove =
      removable && deps.removeAgent
        ? () => deps.removeAgent?.({
            hubId: source.id,
            agentId: offers.presentation?.agentId ?? session.session_id,
            sessionId: session.session_id,
            chat: { boxId: source.boxId, place: source.place },
            source,
            title: sessionTitle(session),
          })
        : undefined;
    let shown = false;
    const view = createAgentChatView({
      replyKey: { hubId: source.place, agentId: session.session_id },
      load: { hubId: source.id, target, fresh: async () => {
        await deps.resume?.refresh();
        const hub = hubNow(screen, deps);
        return hub?.reachable ? hub.sessions : undefined;
      } },
      holdBack: deps.holdBack,
      agentName: session.session_name?.trim(),
      works: () => deps.agent(offers.presentation?.agentId ?? target.agentId, source.place).works,
      refusals: allowRefusals({ hubId: source.id, agentId: target.agentId, terminalEpoch }),
      fetch: (before) =>
        ipc.hubAgentChatTimeline(source.id, target, before, AGENT_CHAT_PAGE, before === undefined && shown && pageInFront(deps)),
      act: (action) =>
        sendChatAction(deps.approvalGate, { hubId: source.id, target, terminalEpoch }, action),
      cloudAnswers: cloudAnswers(localStorage, { hubId: source.id, agentId: target.agentId }),
      copyText: deps.copyText,
      openLink: deps.openLink,
      ...(onRemove ? { onRemove } : {}),
      switchAccount: () => {
        const asks = deps.asks;
        if (!asks?.switchAccount) return undefined;
        const listing = asks.listing();
        const key = currentRowKey(listing, source, session.session_id);
        const view = homeRows(listing).rows.find(({ row }) => row.key === key);
        return view?.row.source.reachable ? asks.switchAccount({ view, status: { kind: "error" } }) : undefined;
      },
      turnFailure: () => {
        const now = presentationNow(screen, deps);
        return now?.displayState === "error" && hubNow(screen, deps)?.reachable !== false
          ? listedTurnFailure(now.turnFailure) : undefined;
      },
      limitResetsAtMs: () => {
        const now = presentationNow(screen, deps);
        return now && isFailedDisplayState(presentedDisplayState(now)) ? now.limitResetsAtMs : undefined;
      },
      repairs: () => {
        const now = presentationNow(screen, deps);
        // The listing can be behind the conversation, of the turn that failed.
        if (now?.displayState !== "waiting" && now?.displayState !== "working") return undefined;
        const nowMs = Date.now();
        // A computer that is away vouches for no time and takes no choice.
        const here = now.displayState === "waiting" && hubNow(screen, deps)?.reachable !== false;
        const wait = here ? faultWait(now, nowMs) : undefined;
        return wait ? { goesOn: goesOn(wait, nowMs, source.id, deps.asks?.faultChoices?.()) } : {};
      },
      ...(shutdown || chatForReading(session)
        ? { closed: closedLine({ shutdown, activityAt: offers.presentation?.activityAt }, Date.now()).line }
        : {}),
      unfinished: (sendGoOn) =>
        shutdown || chatForReading(session)
          ? undefined
          : sessionUnfinishedCard(screen, deps, target.agentId, ({ postId }) => sendGoOn(postId)),
      watch: offers.chat_watch === true ? (notice, load) => ipc.hubAgentChatWatch(source.id, target, notice, load) : undefined,
    });
    return {
      ...view,
      setVisible(visible) {
        shown = visible;
        view.setVisible(visible);
      },
    };
  }
  const target = { boxId: source.boxId, workspaceId: session.workspace_id, sessionId: session.session_id };
  const restingSinceMs = sessionRestingSince(session);
  // The footer Resume button belongs only to unexpected exits (`provider_exited`);
  // stopped unfinished agents offer Go on / It's fine in the quiet unfinished bar
  // so dismissing them never exposes a refused Resume button (#4859).
  const unexpectedExit =
    session.failure?.code === "provider_exited" &&
    session.failure.terminal_epoch === session.terminal_epoch;
  const footerAgent = unexpectedExit ? resumableAgentId(session) : undefined;
  const resume =
    footerAgent && deps.resume && deps.asks
      ? resumeAction(source, session, footerAgent, deps.resume, deps.asks)
      : undefined;
  let shown = false;
  const endedUnfinishedGoOn = (): ((ids: GoOnIds) => Promise<GoOnFailure | undefined>) | undefined => {
    if (shutdown) return undefined;
    const live = sessionNow(screen, deps);
    const agentId = live.presentation?.agentId ?? offers.presentation?.agentId;
    const listing = deps.asks?.listing();
    const place = listing ? writablePlace(source.place, listing) : undefined;
    if (!place) return undefined;
    const write = restingSinceMs !== undefined && agentId ? restingWrite(screen, deps) : undefined;
    const liveResumable = resumableAgentId(live);
    if (!write && !liveResumable) return undefined;
    return async ({ resumeId, postId }: GoOnIds): Promise<GoOnFailure | undefined> => {
      if (write && agentId) {
        const postError = await postGoOnToPlace(place.id, agentId, postId);
        if (postError) return postError;
        await write.open();
        return undefined;
      }
      if (liveResumable) {
        const resumed = await resumeSessionOnly(source, live, liveResumable, resumeId);
        if ("problem" in resumed) {
          if (resumed.problem === "refused") void deps.resume?.refresh().catch(() => {});
          return {
            failed: resumeProblemText(resumed.problem),
            clearResumeId: !resumed.lost,
          };
        }
        if (resumed.outcome === "removed") {
          deps.resume?.leave();
          return undefined;
        }
        void deps.resume?.refresh().catch(() => {});
        const postError = await postGoOnToPlace(place.id, liveResumable, postId);
        if (postError) {
          deps.asks?.notifyProblem?.(postError.failed);
          return postError;
        }
        if (deps.write) {
          await deps.write(place.id, liveResumable, {
            name: sessionTitle(live),
            label: place.hubId === source.id ? source.label : place.label,
          });
        }
        return undefined;
      }
      return undefined;
    };
  };
  const view = createEndedChatView({
    resume,
    unfinished: () => sessionUnfinishedCard(screen, deps, offers.presentation?.agentId, endedUnfinishedGoOn()),
    fetch: () =>
      session.last_conversation === true
        ? ipc.hubConversationTranscript(source.id, target, undefined, CHAT_TRANSCRIPT_LIMIT, shown && pageInFront(deps))
        : Promise.resolve({ outcome: "transcript" as const, entries: [], history_complete: true }),
    readImage: (conversationId, image) => ipc.hubConversationImage(source.id, target, conversationId, image),
    copyText: deps.copyText,
    holdBack: deps.holdBack,
    shutdown,
    ...(offers.presentation?.activityAt === undefined ? {} : { activityAt: offers.presentation.activityAt }),
    ...(restingSinceMs === undefined ? {} : { restingSinceMs }),
    write:
      restingSinceMs === undefined || !offers.presentation?.agentId
        ? undefined
        : () =>
            activeSessionUnfinished(screen, deps, offers.presentation?.agentId) && endedUnfinishedGoOn()
              ? undefined
              : restingWrite(screen, deps),
  });
  return {
    ...view,
    setVisible(visible) {
      shown = visible;
      view.setVisible(visible);
    },
  };
}

interface ChatOnlyDeps {
  readonly resume?: ResumeNavigation;
  /** A paired place keeps drafts even while it can't be reached. */
  readonly place?: (id: string) => PlaceReach | undefined;
  readonly write?: (id: string, agentId: string, target: { name: string; label: string }) => Promise<OpenProblem | undefined>;
  readonly copyText: CopyText;
  /** Opens a page in the system browser, and says so when it can't. */
  readonly openLink: (url: string) => void;
  readonly holdBack: (close: () => void) => () => void;
  /** The way to the session of the agent a conversation is with, and its
   * project, as home lists it. */
  readonly agent: (
    agentId: string,
    place: string,
  ) => ReturnType<typeof agentWay>;
  /** A conversation with an agent of this computer is open, or none. */
  readonly talking: (hubId: string | undefined) => void;
  /** What the card above a conversation's box reads and acts through: what
   * its agent asks the person now (`talkAsk.ts`). */
  readonly asks?: TalkAskApp;
  /** The approval sheet a chat-owned agent's permission answer passes. */
  readonly approvalGate: () => ApprovalGate;
  /** Whether the screen is in front, uncovered by sheets and visible (#5012). */
  readonly inFront?: () => boolean;
  /** Prompt to stop and remove a removable agent from its chat failure surface. */
  readonly removeAgent?: (target: RemovableAgent) => void;
}

/**
 * The chat of the chat-only screen that is up: made when its screen is
 * drawn, kept across renders while that row's screen stays up, and let go
 * once another screen is up. One left while an answer is on its way, which
 * with files takes a while, goes on until that went, and is the one that shows
 * again when its row is opened meanwhile.
 */
export function createChatOnlyScreens(deps: ChatOnlyDeps) {
  let kept: {
    readonly key: string;
    readonly hubId: string;
    readonly chat: ChatOnlyController;
    readonly page: ReturnType<typeof createAgentChatPage>;
    /** Made for an agent that took no messages then. */
    readonly forReading: boolean;
  } | undefined;
  const keyOf = (screen: ChatOnlyScreen) =>
    "talk" in screen
      ? (screen.talk.match === undefined ? screen.talk.key : JSON.stringify([screen.talk.key, screen.talk.match]))
      : JSON.stringify([screen.source.id, screen.source.boxId, screen.session.session_id]);
  /** Those left while an answer is on its way, by their rows' keys. */
  const leaving = new Map<string, ChatOnlyController>();
  const letGo = () => {
    if (!kept) return;
    const { key, chat } = kept;
    kept = undefined;
    deps.talking(undefined);
    const sent = chat.sent?.();
    if (!sent) return chat.dispose();
    chat.setVisible(false);
    leaving.set(key, chat);
    void sent.then(() => end(key, chat));
  };
  /** Ends one that was left, unless its row was opened again. */
  const end = (key: string, chat = leaving.get(key)) => {
    if (!chat || leaving.get(key) !== chat) return;
    leaving.delete(key);
    chat.dispose();
  };
  return {
    hasDraft: (key?: ReplyKey) => kept?.chat.hasDraft?.(key) ?? false,
    needsListing: () => kept?.chat.listed !== undefined,
    listed: () => kept?.chat.listed?.(),
    restingWrite: (screen: SessionChat) => restingWrite(screen, deps),
    /** `waiting`: what waits on the Work list `back` opens (`waitingElsewhere`). */
    render(screen: ChatOnlyScreen, back: () => void, waiting = 0): HTMLElement {
      const key = keyOf(screen);
      const session = "talk" in screen ? undefined : screen.session;
      const shutdown = session && sessionRestingSince(session) !== undefined
        ? providerShutdown(session.provider_id, currentLanguage()) : undefined;
      const forReading = !!shutdown || (!!session && chatForReading(session));
      // Keep an open draft through an unconfirmed cloud turn. A provider
      // shutdown closes the composer as soon as the agent rests.
      if (kept?.key !== key || (kept.forReading && !forReading) || (shutdown && !kept.forReading)) {
        letGo();
        const { source } = "talk" in screen ? screen.talk : screen;
        const chat = leaving.get(key) ?? chatOf(screen, deps, shutdown && t("agents.startFailure.providerShutdown", shutdown));
        kept = { key, hubId: source.id, chat, page: createAgentChatPage((container) => chat.mount(container)), forReading };
        leaving.delete(key);
        if ("talk" in screen) deps.talking(source.id);
      }
      const { chat, page } = kept;
      if (!("talk" in screen)) {
        const { agent_chat, presentation } = screen.session;
        const place = screen.source.label;
        return page.show(
          {
            title: sessionTitle(screen.session),
            // A Chat agent's own chat says its limit itself.
            machine: agent_chat === true ? place : limitedPlace(place, presentation, Date.now()),
            waiting,
          },
          { back },
        );
      }
      const { source, row } = screen.talk;
      const party = talkAgent(row);
      // A background listing can replace the session while the header stays mounted.
      const current = () => party?.agentId ? deps.agent(party.agentId, source.id) : undefined;
      const agent = current();
      chat.agentWorks?.(agent?.works ?? false);
      return page.show(
        {
          title: party?.name ?? t("talk.agent"),
          machine: [agent?.project, source.label].filter(Boolean).join(" · "),
          waiting,
        },
        { back, ...(agent?.open ? { work: () => current()?.open?.() } : {}) },
      );
    },
    restoreReply: () => kept?.chat.restoreReply?.(),
    giveFirst(key: string): void {
      if (kept?.key === key) kept.chat.giveFirst?.();
    },
    /** An answer typed on an alert was not sent: it goes into the conversation's
     * field. One that is open is made again, to show it. */
    putBack(hubId: string, conversation: string, unsent: Unsent): boolean {
      const key = recentKey(hubId, conversation);
      if (kept?.key === key) letGo();
      end(key);
      putBack(localStorage, hubId, conversation, unsent);
      return keptDraft(localStorage, hubId, conversation)?.text.includes(unsent.text) === true;
    },
    /** This computer told of a change in what agents said to the person. */
    told(hubId: string): void {
      if (kept?.hubId === hubId) kept.chat.told?.();
    },
    /** After a render: the chat-only screen now up, or none. Its chat is
     * shown, or kept unseen under the Work list (`visible` false), where it
     * neither reads nor marks anything read; any other is let go. */
    sync(screen: ChatOnlyScreen | undefined, visible = true): void {
      if (!screen || kept?.key !== keyOf(screen)) letGo();
      kept?.chat.setVisible(visible);
      kept?.chat.listed?.();
      // A render follows each listing its computers send and each answer
      // given: what the agent asks is drawn from them.
      kept?.chat.asked?.();
    },
    dispose(): void {
      letGo();
      for (const key of [...leaving.keys()]) end(key);
    },
  };
}
