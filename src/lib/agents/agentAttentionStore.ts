import { create } from "zustand";
import type {
  RecoveryHold,
  SignedOutSwitch,
} from "@/lib/agents/accountRecoveryContract";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** attention 에피소드의 알림 분류 — 표시 상태(blocked)만으로는 승인과 단순
 *  입력 요청(input_required)을 구분할 수 없어 watcher가 전이 시점에 확정한다.
 *  `done` is a finished turn, which takes a next prompt; `input` is a
 *  question or trust prompt open in the terminal, which a prompt would
 *  answer, so it takes none; `signIn` is a provider whose account is signed
 *  out, which runs nothing until someone signs in or switches its account. */
export type AttentionEpisodeKind = "approval" | "done" | "input" | "signIn";

export interface AttentionBump {
  agentId: string;
  kind: AttentionEpisodeKind;
  /** Host generation/counter에서 만든 안정적 사건 id. legacy는 store seq로 폴백. */
  eventId?: string;
  /** Wall-clock time the watcher saw it happen; absent when it happened
   *  while the agent was unobserved. */
  observedAtMs?: number;
}

/** What each Agent's backend recovery does without a person, as the Agent's
 * own backend last reported it. */
export interface AgentRecoveryFacts {
  /** agentId → when the same account continues it after its usage limit
   *  resets (Unix ms). */
  readonly waits: Record<string, number>;
  /** agentId → the terminal in which recovery moves its expired sign-in to
   *  another account. */
  readonly signedOutSwitches: Record<string, SignedOutSwitch>;
  /** The Agents whose backend this window has not heard from yet, so what
   *  its recovery does for them is not known: not known is not "nothing". */
  readonly unknown: Record<string, true>;
  /** agentId → why recovery keeps a waiting Agent on its own account. */
  readonly held?: Record<string, RecoveryHold>;
  /** agentId → whether recovery keeps the Agent on its account at its next
   *  limit (a person's pin, or an account not on the recovery list), for
   *  each Agent whose backend lists it. Absent for the rest: not known. */
  readonly kept?: Record<string, boolean>;
  /** agentId → when the quota group whose limit stopped the terminal Agent
   *  runs again (Unix ms), while nothing continues it by itself. */
  readonly limitsReached?: Record<string, number>;
}

interface AgentAttentionStore {
  /** agentId → attention 에피소드 단조 시퀀스 */
  episodes: Record<string, number>;
  /** agentId → 사용자가 확인(ack)한 마지막 에피소드 시퀀스 */
  acks: Record<string, number>;
  /** agentId → 마지막 에피소드의 알림 분류 */
  episodeKinds: Record<string, AttentionEpisodeKind>;
  /** agentId → 마지막 에피소드의 정확 dedupe id */
  episodeIds: Record<string, string>;
  /** agentId → wall-clock time this window saw the last episode happen,
   *  when it did. Presentation only: unread compares sequences, never clocks. */
  episodeAt: Record<string, number>;
  /** agentId → when this window saw the current wait for a human begin.
   *  Absent while no wait is under way or its start was not observed. */
  waitingSince: Record<string, number>;
  /** agentId → watcher가 해석한 현재 표시 상태 — dot/정렬의 단일 소스 */
  displayStates: Record<string, AgentDisplayState>;
  /** The agents the watcher reads as connecting because their backend's
   *  recovery is moving their expired sign-in to another account. */
  switchingAccount: Record<string, true>;
  /** sessionId → 완료 알림 armed (사용자/위임 입력이 있었던 사이클) */
  armedCompletions: Record<string, true>;
  /** agentId → when the backend continues it on its own after its usage
   *  limit resets (Unix ms), as its backend's recovery last reported. */
  recoveryWaits: AgentRecoveryFacts["waits"];
  /** agentId → the terminal in which its backend's recovery moves its
   *  expired sign-in; the state model reads it. */
  signedOutSwitches: AgentRecoveryFacts["signedOutSwitches"];
  /** The Agents whose recovery facts this window does not know yet; a
   *  sign-out episode waits for them before it calls anyone. */
  recoveryUnknown: AgentRecoveryFacts["unknown"];
  /** agentId → why its backend's recovery keeps the waiting Agent on its
   *  own account, as that backend last reported. */
  recoveryHeld: Record<string, RecoveryHold>;
  /** agentId → whether recovery keeps the Agent on its account, as its
   *  backend last listed; absent while that is not known. */
  recoveryKept: Record<string, boolean>;
  /** agentId → when the quota group whose limit stopped the Agent runs
   *  again, as its backend last listed, while nothing continues it. */
  recoveryLimits: Record<string, number>;
  /** Recovery wait runtime only — the merged facts of every backend. Equal
   *  content keeps the previous records, so readers keyed on them hold. */
  setRecoveryFacts: (facts: AgentRecoveryFacts) => void;
  /** watcher 전용 — 해석 결과를 한 번의 set으로 반영한다. */
  applyAttentionResolution: (update: {
    displayStates: Record<string, AgentDisplayState>;
    bumps: readonly AttentionBump[];
    consumedArms: readonly string[];
    waitingSince?: Record<string, number>;
    switchingAccount?: Record<string, true>;
  }) => void;
  ack: (agentId: string) => void;
  /** 사용자 키 입력·위임 입력이 세션에 들어감 — 완료 알림 1회를 arm */
  armCompletion: (sessionId: string) => void;
  prune: (aliveSessionIds: ReadonlySet<string>, aliveAgentIds: ReadonlySet<string>) => void;
}

function sameRecord<T>(
  left: Readonly<Record<string, T>>,
  right: Readonly<Record<string, T>>,
): boolean {
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every((key) => left[key] === right[key])
  );
}

function sameSignedOutSwitches(
  left: AgentRecoveryFacts["signedOutSwitches"],
  right: AgentRecoveryFacts["signedOutSwitches"],
): boolean {
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every(
      (key) =>
        left[key].terminalEpoch === right[key]?.terminalEpoch &&
        left[key].movingAttentionId === right[key]?.movingAttentionId &&
        left[key].stoppedAttentionId === right[key]?.stoppedAttentionId,
    )
  );
}

function filterKeys<T>(record: Record<string, T>, alive: ReadonlySet<string>) {
  return Object.fromEntries(Object.entries(record).filter(([id]) => alive.has(id)));
}

/** 표시 상태·unread 에피소드용 전용 store. 세션 runtime의 진실은 Host가
 *  다시 보내며 여기에는 UI projection만 남는다.
 *  에피소드 생산자는 agentAttentionWatch 하나뿐이다 — 생산자가 여럿이면
 *  같은 턴이 이중 알림되거나 tier별 에지 감지가 어긋난다. */
export const useAgentAttention = create<AgentAttentionStore>()((set) => ({
  episodes: {},
  acks: {},
  episodeKinds: {},
  episodeIds: {},
  episodeAt: {},
  waitingSince: {},
  displayStates: {},
  switchingAccount: {},
  armedCompletions: {},
  recoveryWaits: {},
  signedOutSwitches: {},
  recoveryUnknown: {},
  recoveryHeld: {},
  recoveryKept: {},
  recoveryLimits: {},
  setRecoveryFacts: ({
    waits,
    signedOutSwitches,
    unknown,
    held = {},
    kept = {},
    limitsReached = {},
  }) =>
    set((s) => {
      const next: Partial<AgentAttentionStore> = {};
      if (!sameRecord(s.recoveryWaits, waits)) next.recoveryWaits = waits;
      if (!sameSignedOutSwitches(s.signedOutSwitches, signedOutSwitches)) {
        next.signedOutSwitches = signedOutSwitches;
      }
      if (!sameRecord(s.recoveryUnknown, unknown)) next.recoveryUnknown = unknown;
      if (!sameRecord(s.recoveryHeld, held)) next.recoveryHeld = held;
      if (!sameRecord(s.recoveryKept, kept)) next.recoveryKept = kept;
      if (!sameRecord(s.recoveryLimits, limitsReached)) {
        next.recoveryLimits = limitsReached;
      }
      return Object.keys(next).length === 0 ? s : next;
    }),
  applyAttentionResolution: ({
    displayStates,
    bumps,
    consumedArms,
    waitingSince,
    switchingAccount,
  }) =>
    set((s) => {
      const next: Partial<AgentAttentionStore> = { displayStates };
      if (waitingSince) next.waitingSince = waitingSince;
      if (switchingAccount) next.switchingAccount = switchingAccount;
      if (bumps.length > 0) {
        const episodes = { ...s.episodes };
        const episodeKinds = { ...s.episodeKinds };
        const episodeIds = { ...s.episodeIds };
        const episodeAt = { ...s.episodeAt };
        for (const bump of bumps) {
          const episode = (episodes[bump.agentId] ?? 0) + 1;
          episodes[bump.agentId] = episode;
          episodeKinds[bump.agentId] = bump.kind;
          episodeIds[bump.agentId] =
            bump.eventId ?? `local:${bump.agentId}:${episode}`;
          if (bump.observedAtMs === undefined) delete episodeAt[bump.agentId];
          else episodeAt[bump.agentId] = bump.observedAtMs;
        }
        next.episodes = episodes;
        next.episodeKinds = episodeKinds;
        next.episodeIds = episodeIds;
        next.episodeAt = episodeAt;
      }
      if (consumedArms.length > 0) {
        const armedCompletions = { ...s.armedCompletions };
        for (const sessionId of consumedArms) delete armedCompletions[sessionId];
        next.armedCompletions = armedCompletions;
      }
      return next;
    }),
  ack: (agentId) =>
    set((s) => {
      const episode = s.episodes[agentId] ?? 0;
      if ((s.acks[agentId] ?? 0) >= episode) return s;
      return { acks: { ...s.acks, [agentId]: episode } };
    }),
  armCompletion: (sessionId) =>
    set((s) =>
      s.armedCompletions[sessionId]
        ? s
        : { armedCompletions: { ...s.armedCompletions, [sessionId]: true } },
    ),
  prune: (aliveSessionIds, aliveAgentIds) =>
    set((s) => {
      const next = {
        armedCompletions: filterKeys(s.armedCompletions, aliveSessionIds),
        episodes: filterKeys(s.episodes, aliveAgentIds),
        acks: filterKeys(s.acks, aliveAgentIds),
        episodeKinds: filterKeys(s.episodeKinds, aliveAgentIds),
        episodeIds: filterKeys(s.episodeIds, aliveAgentIds),
        episodeAt: filterKeys(s.episodeAt, aliveAgentIds),
        waitingSince: filterKeys(s.waitingSince, aliveAgentIds),
        displayStates: filterKeys(s.displayStates, aliveAgentIds),
        switchingAccount: filterKeys(s.switchingAccount, aliveAgentIds),
        recoveryWaits: filterKeys(s.recoveryWaits, aliveAgentIds),
        signedOutSwitches: filterKeys(s.signedOutSwitches, aliveAgentIds),
        recoveryUnknown: filterKeys(s.recoveryUnknown, aliveAgentIds),
        recoveryHeld: filterKeys(s.recoveryHeld, aliveAgentIds),
        recoveryKept: filterKeys(s.recoveryKept, aliveAgentIds),
        recoveryLimits: filterKeys(s.recoveryLimits, aliveAgentIds),
      };
      const unchanged = (Object.keys(next) as (keyof typeof next)[]).every(
        (key) => Object.keys(next[key]).length === Object.keys(s[key]).length,
      );
      return unchanged ? s : next;
    }),
}));

/** agentId가 unread인가 — 에피소드 seq가 ack seq보다 크면 참. */
export function isAgentUnread(
  episodes: Record<string, number>,
  acks: Record<string, number>,
  agentId: string,
): boolean {
  return (episodes[agentId] ?? 0) > (acks[agentId] ?? 0);
}
