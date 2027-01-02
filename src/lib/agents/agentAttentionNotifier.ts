// 알림·dot·피드의 단일 신호원 통합 (알림 리치화 §B-②, bd sbm).
//
// attention 에피소드(agentAttentionWatch가 만든 해석-상태 전이)가 유일한
// 사건이고, 시스템 알림은 에피소드에서 파생된다. kind/state는 전이 시점에
// 에피소드에 실려 오므로 여기서 상태를 재해석하지 않는다. 억제(보고 있는
// pane, 설정, 스로틀)는 이 알림 계층에만 산다.

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  beginTrackingAgentAlert,
  holdAgentAlertWithdrawal,
  isAppAlertAlreadyRead,
  isAppLimitAlertSettled,
  isAppWaitAlertSettled,
  type TrackedAgentAlert,
  type TrackedAlertHandle,
} from "@/lib/agents/agentAlertWithdrawal";
import {
  type AttentionEpisodeKind,
  useAgentAttention,
} from "@/lib/agents/agentAttentionStore";
import type { RecoveryLimitReached } from "@/lib/agents/accountRecoveryContract";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { agentRecoveryBackendProfileId, refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { waitingRestart } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import {
  structuredAgentActivity,
  structuredAgentHmuxState,
  structuredAgentWait,
} from "@/lib/agents/structuredAgentRuntime";
import { matchedLimitReached } from "@/lib/agents/terminalTurnFailure";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { pendingApproval } from "@/lib/agents/approvalRequest";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import { pathBasename } from "@/lib/files/paths";
import { currentHubAlertRules } from "@/lib/hub/alertRules";
import { agentOnHost } from "@/lib/hub/agentOnHost";
import { agentSeatKey, chatOwnedAgent } from "@/lib/hub/sidebarLayout";
import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import type { DureAgentActivityWaitV1 } from "@/lib/ipc/dureAgentActivity";
import { sshHostIdsByProfile } from "@/lib/ipc/dureBackendProfiles";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import {
  type NotificationDispatchReceipt,
  type NotificationPaneTarget,
  pushAgentNotification,
} from "@/lib/ipc/notifications";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { agentAlertTarget } from "@/lib/settings/notificationActivation";
import { selectNotificationPaneTarget } from "@/lib/settings/notificationPaneTarget";
import { notifyPrefs, systemNotify } from "@/lib/settings/notify";
import { shellPaneSession, shellPaneTitle } from "@/lib/spaces/shellRow";
import type { ChatMessagePlace } from "@/lib/team/chatAlerts";
import { windowChatViews } from "@/lib/team/chatViews";
import {
  agentPaneLocations,
  isAgentPaneSeen,
  terminalPaneLocations,
} from "@/lib/workspace/layout/agentPaneLocations";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";
import { getDockview, mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { isAlertingWindow } from "@/lib/workspace/window/alertingWindow";
import { useStore } from "@/store";

/** What alerts the person. A finished turn raises no alert of its own
 * (#3124): an agent that has something for the person writes to them in
 * Work, and that message alerts; the row's unread dot stays either way. */
export type AgentNotificationKind =
  | Exclude<AttentionEpisodeKind, "done">
  | "exited"
  | "message";

type PhonePushKind = Parameters<typeof pushAgentNotification>[0]["kind"];

/**
 * How one kind of agent event reaches the person: which switch enables it,
 * whether a visible pane silences it, and
 * which phone push it rides. Every kind, including a new one, is decided here.
 */
interface AgentNotificationPolicy {
  /** The Settings switch that turns this kind's desktop notification on. */
  readonly pref: "approvalRequired" | "agentExited" | "agentMessage";
  /** Whether "Suppress while focused" applies to this kind. */
  readonly suppressWhenVisible: boolean;
  /** The phone push kind the event rides, or none. */
  readonly phone: PhonePushKind | null;
  /** A click opens the agent in Work where its request is answered: the card
   *  (#3113) or its own terminal (#4173); otherwise the pane. */
  readonly answeredInWork: boolean;
}

const NOTIFICATION_POLICY: Readonly<Record<AgentNotificationKind, AgentNotificationPolicy>> = {
  approval: { pref: "approvalRequired", suppressWhenVisible: true, phone: "approval", answeredInWork: true },
  failure: { pref: "approvalRequired", suppressWhenVisible: true, phone: "failure", answeredInWork: false },
  // A question or trust prompt open in the terminal waits for the person, as
  // an approval does, under the same switch. A worker's reaches here only
  // once its lead had its time to answer (`leadAnswersUntil`).
  input: { pref: "approvalRequired", suppressWhenVisible: true, phone: "input", answeredInWork: true },
  // A signed-out agent cannot go on by itself, a managed one included:
  // only a person can sign it in. Phones hear it on
  // the input push, whose body is generic, under the same "all" preference
  // that hears a question.
  signIn: { pref: "approvalRequired", suppressWhenVisible: true, phone: "input", answeredInWork: true },
  exited: { pref: "agentExited", suppressWhenVisible: true, phone: null, answeredInWork: false },
  // `dure notify`: a visible pane shows nothing of it, so does not hide it; its
  // kept conversation in view does (`kept`). A backend raises the phones' part itself (`phone_hub/notices.rs`).
  message: { pref: "agentMessage", suppressWhenVisible: false, phone: null, answeredInWork: false },
};

/** The agent a notification names, as a receipt reports it. */
export interface AgentNotificationSender {
  id: string;
  name: string;
  project?: string;
}

/** Why a surface was not asked to show the notification at all. */
type NotificationSkip =
  | "no_agent"
  | "muted"
  | "rate_limited";

type AgentNotificationDesktopReceipt =
  | { status: "shown" }
  | { status: "disabled" }
  | { status: "permission_denied"; reason: "permission-denied" | "permission-not-requested" }
  | { status: "failed"; reason: string }
  | { status: "not_sent"; reason: NotificationSkip | "visible" | "throttled" };

type AgentNotificationPhoneReceipt =
  /** Handed to the paired Hub's push path, which decides the recipients. */
  | { status: "queued" }
  | { status: "not_sent"; reason: NotificationSkip | "unsupported" | "no_event" };

/** What each surface did with one notification. */
export interface AgentNotificationReceipt {
  agent: AgentNotificationSender | null;
  desktop: AgentNotificationDesktopReceipt;
  phone: AgentNotificationPhoneReceipt;
}

/** A receipt for a notification no surface was asked to show. */
export function skippedAgentNotification(
  agent: AgentNotificationSender | null,
  reason: NotificationSkip,
): AgentNotificationReceipt {
  return {
    agent,
    desktop: { status: "not_sent", reason },
    phone: { status: "not_sent", reason },
  };
}

type NotificationPane = Pick<NotificationPaneTarget, "desktopId" | "panelId">;

type StoreAgent = ReturnType<typeof useStore.getState>["agents"][number];

export function agentNotificationTitle({ name, project }: { name: string; project?: string }): string {
  return project ? `${name} · ${project}` : name;
}

/** The agent a notification names and its title; a command run outside any
 *  agent gets a title that names neither an agent nor the product. */
export function agentNotificationSender(
  agent: StoreAgent | null,
  server?: string,
): {
  sender: AgentNotificationSender | null;
  title: string;
} {
  if (!agent) {
    // A command's message names the server it ran on, so one from a server
    // never reads as this computer's.
    const title =
      server === undefined
        ? t("notifications.agentMessage.personTitle")
        : t("notifications.agentMessage.serverCommandTitle", { server });
    return { sender: null, title };
  }
  const project = useStore.getState().projects.find((p) => p.id === agent.projectId);
  const name = agentDisplayName(agent);
  const sender = { id: agent.id, name, ...(project ? { project: project.name } : {}) };
  return { sender, title: agentNotificationTitle(sender) };
}

function desktopReceipt(receipt: NotificationDispatchReceipt): AgentNotificationDesktopReceipt {
  if (receipt.accepted) return { status: "shown" };
  if (receipt.reason === "permission-denied" || receipt.reason === "permission-not-requested") {
    return { status: "permission_denied", reason: receipt.reason };
  }
  return { status: "failed", reason: receipt.reason ?? "dispatch-failed" };
}

/** What an episode's alert says. A sign-out says what the Work detail and
 *  the phone card say. */
const EPISODE_NOTIFICATION_BODY: Readonly<Record<Exclude<AttentionEpisodeKind, "done">, string>> = {
  approval: "agents.attention.approvalNeeded",
  failure: "agents.chat.lifecycle.turn_failed",
  signIn: "agents.status.signedOutGuidance",
  input: "agents.chat.questionRequired",
};

/** What a Chat's error alert says when its queued prompt waits on its own
 *  login, a Resume or a person's fix (#3475): the login as its composer
 *  words it, that the session ended, as its status card says, or the fix
 *  and the Resume after it, as its composer says. */
function waitNotificationBody(
  wait: DureAgentActivityWaitV1 | undefined,
): string | undefined {
  const waiting = waitingRestart(wait);
  if (waiting?.kind === "login") return waiting.message;
  if (waiting?.kind === "person") return t("agents.chat.waitsForFix");
  return waiting && t("sessions.recovery.ended");
}

export function episodeNotificationBody(
  kind: Exclude<AttentionEpisodeKind, "done">,
  /** What a Chat's queued prompt waits on, as its backend reads it. */
  wait?: DureAgentActivityWaitV1,
): string {
  if (kind === "failure") {
    const reason = waitNotificationBody(wait);
    if (reason) return reason;
  }
  return t(EPISODE_NOTIFICATION_BODY[kind]);
}

/**
 * The approval a phone alert may answer with Allow once and Deny: the Host's
 * pending request, by its identity, when both can be given now. Anything
 * else is answered where the person can read it.
 */
function alertApproval(
  runtime: HmuxAgentRuntimeState | undefined,
): { attentionId: string; terminalEpoch: string } | undefined {
  const approval = pendingApproval(runtime);
  if (!runtime || !approval) return undefined;
  const { choices } = approval.request;
  return choices.includes("approve") && choices.includes("deny")
    ? { attentionId: approval.attentionId, terminalEpoch: runtime.terminalEpoch }
    : undefined;
}

/** The activity feed already identifies the pending permission. */
function alertChatApproval(agent: StoreAgent) {
  const activity = structuredAgentActivity(agent, useStore.getState().structuredAgentRuntimeTiers);
  if (activity?.attention !== "approval_required") return;
  const { attentionId: requestId, interactionSessionId } = activity;
  const opaque = /^[A-Za-z0-9._:+-]{1,256}$/;
  if (requestId && interactionSessionId && opaque.test(requestId) && opaque.test(interactionSessionId)) {
    return { interactionSessionId, requestId };
  }
}

/** 에피소드 증가분 추출 — subscribe 콜백의 (prev, next)에서 이번에 bump된
 *  agentId 목록을 얻는다. 순수 함수. */
export function diffEpisodeBumps(
  prev: Record<string, number>,
  next: Record<string, number>,
): string[] {
  const bumped: string[] = [];
  for (const [agentId, episode] of Object.entries(next)) {
    if (episode > (prev[agentId] ?? 0)) bumped.push(agentId);
  }
  return bumped;
}

const lastNotified = new Map<string, number>();

/** The phone's share of one event. The phone's preference and recipient
 *  authority belong to the paired Hub; desktop visibility and the per-kind
 *  switches apply only to this screen. */
function pushToPhone(
  agent: StoreAgent | null,
  policy: AgentNotificationPolicy,
  eventId: string | undefined,
): AgentNotificationPhoneReceipt {
  if (!agent) return { status: "not_sent", reason: "no_agent" };
  if (!policy.phone) return { status: "not_sent", reason: "unsupported" };
  if (!eventId) return { status: "not_sent", reason: "no_event" };
  const kind = policy.phone;
  const sessionId = agentSeatKey(agent);
  const runtime = useStore.getState().sessionAgentRuntimeState[agent.sessionId];
  const asking = kind === "approval" && sessionId;
  const chat = chatOwnedAgent(agent);
  const approval = asking && !chat ? alertApproval(runtime) : undefined;
  const chatApproval = asking && chat ? alertChatApproval(agent) : undefined;
  const { projects, sshHosts } = useStore.getState();
  void pushAgentNotification(
    {
      kind,
      eventId,
      ...(sessionId ? { sessionId } : {}),
      ...(chatApproval ? { chatApproval } : {}),
      ...(approval ? { approval } : {}),
    },
    agent.provider,
    agentOnHost(
      agent,
      projects,
      sshHostIdsByProfile(useBackendCompatibilityStore.getState().profiles, sshHosts),
    ),
  ).catch(() => {
    console.warn("Could not deliver the agent event to paired phone notifications");
  });
  return { status: "queued" };
}

/**
 * One notification for the person, from an agent or, with `agentId` null,
 * from a free terminal or a command run outside any agent. Sent only when it passes the kind's
 * policy, the preferences, visibility suppression and the throttle. Its
 * callers run in the window that shows the app's alerts (alertingWindow.ts).
 */
export async function notifyAgentEvent(
  agentId: string | null,
  kind: AgentNotificationKind,
  body: string,
  options?: {
    eventId?: string;
    /** The person's name for the server a command's message came from. */
    server?: string;
    /** The conversation an agent's message is kept in (#2968), which a
     *  click on its alert opens in Work (#3105). */
    kept?: ChatMessagePlace;
    /** The words are an answer in the agent's own pane (#3242): a visible
     *  pane shows it, so hides the alert. */
    inPane?: boolean;
    /** A notice for Work as a whole, with no single pane to open. */
    workTitle?: string;
    /** The free terminal the alert is about: its title, and the pane a click
     *  opens and that hides the alert while it is seen. */
    terminal?: { title: string; pane: NotificationPane | undefined };
    /** Withdrawal tracking metadata for notices whose matter settles via read
     *  marks, Work conversations, or limit state (#5689). */
    track?: TrackedAgentAlert;
    /** Custom withdrawal tracker invoked only once suppression checks pass
     *  (used by free terminals outside `useAgentAttention`). */
    beginTrack?: () => TrackedAlertHandle;
  },
): Promise<AgentNotificationReceipt> {
  const policy = NOTIFICATION_POLICY[kind];
  const agent =
    agentId === null ? null : useStore.getState().agents.find((a) => a.id === agentId);
  if (agent === undefined) return skippedAgentNotification(null, "no_agent");
  const { sender, title } = agentNotificationSender(agent, options?.server);
  const np = notifyPrefs();
  // The person muted this agent: no desktop alert and no phone push. Its
  // attention episode, unread dot and Needs you entry are not touched.
  if (agent && agentNotificationsMuted(agent)) {
    return skippedAgentNotification(sender, "muted");
  }
  const phone = pushToPhone(agent, policy, options?.eventId);
  if (!np.enabled || !np[policy.pref]) return { agent: sender, desktop: { status: "disabled" }, phone };
  const st = useStore.getState();
  const terminalPane = options?.terminal?.pane;
  if ((policy.suppressWhenVisible || (agent && options?.inPane)) && np.suppressWhenVisible) {
    const api = getDockview(st.activeSpaceId);
    const panel = agent
      ? api && findAgentPanel(api, agent.id)
      : terminalPane?.desktopId === st.activeSpaceId
        ? api?.getPanel(terminalPane.panelId)
        : undefined;
    // AgentPanel의 unread ack와 같은 술어 — 억제와 ack가 어긋나면 알림 없이
    // 보이지 않는 dot만 남는다 (최대화된 다른 그룹 케이스). A pane behind the
    // Work view is not seen either.
    if (isAgentPaneSeen(panel?.api, document.hasFocus())) {
      return { agent: sender, desktop: { status: "not_sent", reason: "visible" }, phone };
    }
  }
  // A focused window that shows the newest of the conversation a message is
  // kept in shows the person the message itself (#2968).
  if (options?.kept && np.suppressWhenVisible && windowChatViews.shows(options.kept)) {
    return { agent: sender, desktop: { status: "not_sent", reason: "visible" }, phone };
  }
  // Host 사건은 native adapter의 bounded exact-id receipt가 중복을 판정한다.
  // 서로 다른 연속 counter를 시간 throttle로 잃지 않도록 legacy에만 적용한다.
  if (!options?.eventId) {
    const now = Date.now();
    const notificationId = `${agentId}:${kind}`;
    if (now - (lastNotified.get(notificationId) ?? 0) < 2_000) {
      return { agent: sender, desktop: { status: "not_sent", reason: "throttled" }, phone };
    }
    lastNotified.set(notificationId, now);
  }
  if (options?.track && isAppAlertAlreadyRead(options.track)) {
    return { agent: sender, desktop: { status: "not_sent", reason: "visible" }, phone };
  }
  const trackedAlert: TrackedAgentAlert | undefined =
    options?.track ??
    (agent && kind !== "message" && options?.eventId
      ? {
          kind: "wait",
          eventId: options.eventId,
          agentId: agent.id,
          wait: kind,
        }
      : undefined);
  const tracked = options?.beginTrack
    ? options.beginTrack()
    : trackedAlert
      ? beginTrackingAgentAlert(trackedAlert)
      : undefined;
  const receipt = await systemNotify(options?.workTitle ?? options?.terminal?.title ?? title, body, {
    eventId: options?.eventId,
    target: agentAlertTarget({
      pane: agent ? agentPaneTarget(st, agent.id) : terminalPane,
      work: options?.workTitle ? "list" : options?.kept,
      asking: policy.answeredInWork ? agent?.id : undefined,
      windowLabel: getCurrentWebviewWindow().label,
    }),
  });
  tracked?.finish(receipt.accepted);
  return { agent: sender, desktop: desktopReceipt(receipt), phone };
}

/** The pane a click on the agent's notification opens. */
function agentPaneTarget(st: ReturnType<typeof useStore.getState>, agentId: string) {
  const mounted = mountedDockviewEntries();
  return alertPane(
    st.activeSpaceId,
    mounted,
    agentPaneLocations(st.layouts, mounted).filter((pane) => pane.agentId === agentId),
  );
}

function alertPane(
  activeSpaceId: string,
  mounted: ReturnType<typeof mountedDockviewEntries>,
  candidates: readonly NotificationPane[],
): NotificationPane | undefined {
  const mountedSpaces = new Set(mounted.map(([desktopId]) => desktopId));
  const mountedCandidates = candidates.filter((pane) => mountedSpaces.has(pane.desktopId));
  return selectNotificationPaneTarget(
    activeSpaceId,
    mountedCandidates.length > 0 ? mountedCandidates : candidates,
  );
}

/** One notification about a free terminal, titled by its agent, else as a
 * terminal, with its folder. A session no pane shows has nothing to open and tells nothing.
 * Resolves to whether the desktop notification was shown. */
export async function notifyTerminalEvent(
  sessionId: string,
  kind: Exclude<AgentNotificationKind, "message">,
  body: string,
  eventId?: string,
  beginTrack?: () => TrackedAlertHandle,
): Promise<boolean> {
  const st = useStore.getState();
  const mounted = mountedDockviewEntries();
  const candidates = terminalPaneLocations(sessionId, st.layouts, mounted);
  if (candidates.length === 0) return false;
  const session = shellPaneSession({ sessionId, cwd: candidates[0].cwd }, st);
  const receipt = await notifyAgentEvent(null, kind, body, {
    eventId,
    ...(beginTrack ? { beginTrack } : {}),
    terminal: {
      title: agentNotificationTitle({
        name: session.provider ? shellPaneTitle(session) : t("common.terminal"),
        project: pathBasename(session.cwd),
      }),
      pane: alertPane(st.activeSpaceId, mounted, candidates),
    },
  });
  return receipt.desktop.status === "shown";
}

/** Whether the Agent's backend stopped it to rest it or for a change, so its
 * exit is no news. A backend that can't say leaves the exit news. */
async function stoppedByItsBackend(agentId: string): Promise<boolean> {
  const { agents, projects } = useStore.getState();
  const agent = agents.find((item) => item.id === agentId);
  const profileId = agent && agentRecoveryBackendProfileId(agent, projects);
  if (!profileId) return false;
  const runtime = await createDureAgentRuntimeClient({ profileId }).inspect(agentId).catch(() => undefined);
  return runtime?.state === "dormant" || runtime?.state === "transitioning";
}

let exitedNoticeSeq = 0;

/** An agent's process the Host reports gone, told once: every window sees
 * the exit, and the window that shows the app's alerts tells it. One that its
 * backend put to rest is not told (#3928): its rows say that it rests. */
export async function notifyAgentExited(agentId: string): Promise<void> {
  // Capture the exited epoch before async IPC so a restart in flight cannot
  // stamp the exit notification with a newer epoch.
  const before = useStore.getState();
  const exitedAgent = before.agents.find((item) => item.id === agentId);
  const epoch = exitedAgent && before.sessionAgentRuntimeState[exitedAgent.sessionId]?.terminalEpoch;
  const eventId = epoch ? `exited:${agentId}:${epoch}` : `exited:${agentId}:${++exitedNoticeSeq}`;
  // Each window lists its agents itself: it asks who rests now.
  refreshAgentRecovery();
  if (!(await isAlertingWindow().catch(() => false))) return;
  // The backend may have recorded the rest only after the read above.
  if (await stoppedByItsBackend(agentId)) return refreshAgentRecovery();
  if (isAppWaitAlertSettled(agentId, "exited", eventId)) return;
  await notifyAgentEvent(agentId, "exited", t("app.notifications.agentProcessExited"), { eventId });
}

function limitNotificationBody(resetsAtMs?: number): string {
  return resetsAtMs !== undefined && resetsAtMs > Date.now()
    ? t("agents.row.limitReached", {
        time: clockTimeLabel(resetsAtMs, currentLang()),
      })
    : t("agents.status.limitReached");
}

function knownLimitResetMs(
  agent: StoreAgent,
  sessionAgentRuntimeState: ReturnType<typeof useStore.getState>["sessionAgentRuntimeState"],
  structuredAgentRuntimeTiers: ReturnType<typeof useStore.getState>["structuredAgentRuntimeTiers"],
  recoveryLimit?: RecoveryLimitReached,
  chatLimit?: RecoveryLimitReached,
): number | undefined {
  if (agent.interactionProfile?.kind === "structured_protocol") {
    const activity = structuredAgentActivity(agent, structuredAgentRuntimeTiers);
    return matchedLimitReached(
      activity ? structuredAgentHmuxState(activity) : undefined,
      chatLimit,
    )?.resetsAtMs;
  }
  return matchedLimitReached(
    sessionAgentRuntimeState[agent.sessionId],
    recoveryLimit,
  )?.resetsAtMs;
}

/** One confirmed limit belongs to the backend's grouped notice on both
 * surfaces. Keep the ordinary failure alert when the lookup is unavailable. */
async function announceEpisode(
  agentId: string,
  kind: Exclude<AttentionEpisodeKind, "done">,
  eventId?: string,
  displayState?: AgentDisplayState,
  recoveryLimit?: RecoveryLimitReached,
  chatLimit?: RecoveryLimitReached,
): Promise<void> {
  const { agents, projects, sessionAgentRuntimeState, structuredAgentRuntimeTiers } = useStore.getState();
  const agent = agents.find((item) => item.id === agentId);
  // Read as the episode is announced: by the time the limit lookup
  // answers, the tier may hold a later reading.
  const wait = agent && structuredAgentWait(agent, structuredAgentRuntimeTiers);
  let body = episodeNotificationBody(kind, wait);
  // A Claude limit dialog without a future reset (`Undecided`, an active move
  // taking past the grace, or an expired cached reset) is still owned by the
  // backend's LimitNotices even when `limitsReached` omits it (#4724).
  const terminalDialog =
    kind === "input" &&
    agent !== undefined &&
    sessionAgentRuntimeState[agent.sessionId]?.inputReason === "terminal_dialog";
  const limitCandidate = kind === "failure" || terminalDialog;
  let isLimit = displayState === "limit";
  const noticeOn = currentHubAlertRules().agentMessages;
  if (limitCandidate && eventId) {
    if (noticeOn) {
      const profile = agent && agentRecoveryBackendProfileId(agent, projects);
      if (profile && await createAccountRecoveryClient(profile).ownsLimit(agentId, eventId).catch(() => false)) return;
    } else if (!isLimit && terminalDialog && notifyPrefs().enabled) {
      // With "Messages from agents" off while desktop alerts stay on, ask
      // whether this terminal dialog is a limit without a reset yet so the
      // desktop alert says "Limit reached" rather than "needs an answer" (#4724).
      const profile = agent && agentRecoveryBackendProfileId(agent, projects);
      if (profile && await createAccountRecoveryClient(profile).ownsLimit(agentId, eventId).catch(() => false)) {
        isLimit = true;
      }
    }
  }
  if (terminalDialog && !isLimit && useAgentAttention.getState().displayStates?.[agentId] === "limit") {
    isLimit = true;
  }
  if (isLimit) {
    const resetsAtMs = agent
      ? knownLimitResetMs(
          agent,
          sessionAgentRuntimeState,
          structuredAgentRuntimeTiers,
          recoveryLimit,
          chatLimit,
        )
      : undefined;
    body = limitNotificationBody(resetsAtMs);
  }
  // If the request settled while the async limit check awaited, skip showing a
  // stale alert (#5689). Limit stops use limit-stop semantics so Claude's
  // terminal_dialog ("input" <-> "limit") and resting "exited" stay active.
  if (eventId) {
    const settled = isLimit
      ? isAppLimitAlertSettled(agentId)
      : isAppWaitAlertSettled(agentId, kind, eventId);
    if (settled) return;
  }
  await notifyAgentEvent(agentId, kind, body, {
    eventId,
    ...(isLimit && eventId
      ? { track: { kind: "limit", eventId, agentId, waiting: false } }
      : {}),
  });
}

/** 에피소드 → 알림 구독 설치. The window that shows the app's alerts runs it
 * while it does. 권한 판정과 receipt는 native adapter가 소유하고, 부팅 중에는
 * 권한을 요청하지 않는다. */
export function installAgentAttentionNotifier(): () => void {
  const releaseWithdrawal = holdAgentAlertWithdrawal();
  // The episodes this notifier last announced from. A listener's `previous`
  // is not that: an episode the watcher records while the store dispatches an
  // earlier change (new recovery facts) reaches this listener twice, nested
  // and then with the outer change's older state.
  let announced = useAgentAttention.getState().episodes;
  const stopEpisodes = useAgentAttention.subscribe((state) => {
    // Display-only refreshes do not require notification work.
    if (state.episodes === announced) return;
    const previous = announced;
    announced = state.episodes;
    for (const agentId of diffEpisodeBumps(previous, state.episodes)) {
      const kind = state.episodeKinds[agentId] ?? "done";
      // A finished turn alerts nothing by itself (#3124).
      if (kind === "done") continue;
      void announceEpisode(
        agentId,
        kind,
        state.episodeIds[agentId],
        state.displayStates[agentId],
        state.recoveryLimits?.[agentId],
        state.chatLimits?.[agentId],
      );
    }
  });
  return () => {
    stopEpisodes();
    releaseWithdrawal();
  };
}
