import type { AppWriteRequest } from "@/lib/ipc/appWrites";
import type { WaitingReview } from "@/lib/ipc/dureProjects";
import type { LimitMove } from "@/lib/ipc/dureAccountRecovery";
import { pageWork } from "@/lib/workspace/performance/pageWork";
import { create } from "zustand";
import type {
  RecoveryFault,
  RecoveryFaultOver,
  RecoveryHold,
  RecoveryLimitReached,
  SignedOutSwitch,
} from "@/lib/agents/accountRecoveryContract";
import {
  type AgentReadMarks,
  type AgentTurns,
  carriedWatchedCount,
  resultUnread,
  withCarriedReadMark,
  withReadMarks,
  withReadThrough,
} from "@/lib/agents/agentReadMarks";
import {
  type AgentDisplayState,
  type RestingAfterFailure,
  restingMarkState,
  shownAgentState,
} from "@/lib/agents/agentStateModel";
import { type HeavyTurnWait, sameHeavyTurnWait } from "@/lib/work/heavyTurnWait";
import type { Provider } from "@/types";

/** attention 에피소드의 알림 분류 — 표시 상태(blocked)만으로는 승인과 단순
 *  입력 요청(input_required)을 구분할 수 없어 watcher가 전이 시점에 확정한다.
 *  `done` is a finished turn, which takes a next prompt; `input` is a
 *  question or trust prompt open in the terminal, which a prompt would
 *  answer, so it takes none; `signIn` is a provider whose account is signed
 *  out, which runs nothing until someone signs in or switches its account. */
export type AttentionEpisodeKind = "approval" | "failure" | "done" | "input" | "signIn";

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
  readonly limitMoves?: readonly LimitMove[];
  /** Agent id → backend profile → planned resume time, a reported stop, or
   *  null for neither. A stop can still be awaiting a usage reading. */
  readonly limitRecovery?: Record<string, Record<string, number | "stopped" | null>>;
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
  /** The terminal Agents whose move to another provider waits until their
   *  person sent or cleared the text typed there (#2857). */
  readonly movesHeldForText?: Record<string, true>;
  /** agentId → whether recovery keeps the Agent on its account at its next
   *  limit (a person's pin, or an account not on the recovery list), for
   *  each Agent whose backend lists it. Absent for the rest: not known. */
  readonly kept?: Record<string, boolean>;
  /** agentId → the terminal limit episode that stopped the Agent while
   *  nothing continues it by itself (agy's quota group or Claude's limit
   *  dialog, #4592), with when the limit resets (Unix ms). */
  readonly limitsReached?: Record<string, RecoveryLimitReached>;
  /** agentId → the usage limit that stopped the Chat Agent's last turn: the
   *  failed item (`attentionId`) and when the limit resets (Unix ms). */
  readonly chatLimits?: Record<string, RecoveryLimitReached>;
  /** agentId → the terminal limit episode whose reset its wait is for. */
  readonly waitedLimits?: Record<string, RecoveryLimitReached>;
  /** agentId → the other provider it goes on with when that wait is over
   *  (#2857); absent where it goes on with its own. */
  readonly resumesOn?: Record<string, Provider>;
  /** agentId → the passing fault it waits after (#4529), beside its wait. */
  readonly faults?: Record<string, RecoveryFault>;
  /** agentId → the error its backend goes on after no more, null while it
   *  named none. Only the Agents whose passing faults it repairs. */
  readonly faultsOver?: Record<string, RecoveryFaultOver | null>;
  /** agentId → since when it rests (Unix ms): Dure stopped it while it was
   *  idle and keeps its conversation, until a message or a person wakes it. */
  readonly restingSince?: Record<string, number>;
  /** Those of them whose last turn failed. */
  readonly restingAfterFailure?: Record<string, RestingAfterFailure>;
  /** agentId → privacy-safe heavy-command turn wait (`dure turn`, #4860). */
  readonly heavyTurnWaits?: Record<string, HeavyTurnWait>;
}

/** What says whether an Agent has a result nobody has read (#2056): its
 *  turn count now, how far the person read each count, and the count this
 *  window watched it finish a turn in. */
export interface AgentReadFacts {
  /** agentId → the count its runtime numbers its finished turns in now and
   *  how many it finished there, as the watcher last read them. */
  readonly turns: Readonly<Record<string, AgentTurns>>;
  /** agentId → how far the person has read each of its turn counts: its
   *  backend's marks, raised by what this window acknowledged. */
  readonly readMarks: Readonly<Record<string, AgentReadMarks>>;
  /** agentId → the count in which this window watched it finish a turn. */
  readonly watchedFinishes: Readonly<Record<string, string>>;
}

interface AgentAttentionStore extends AgentReadFacts {
  /** agentId → attention 에피소드 단조 시퀀스 */
  episodes: Record<string, number>;
  turns: Record<string, AgentTurns>;
  readMarks: Record<string, AgentReadMarks>;
  watchedFinishes: Record<string, string>;
  /** The Agents whose backend's marks this window has read. Only theirs say
   *  what is read; another's say nothing yet. */
  readMarksKnown: Record<string, true>;
  /** agentId → 마지막 에피소드의 알림 분류 */
  episodeKinds: Record<string, AttentionEpisodeKind>;
  /** agentId → 마지막 에피소드의 정확 dedupe id */
  episodeIds: Record<string, string>;
  /** agentId → wall-clock time this window saw the last episode happen,
   *  when it did. Presentation only: unread compares sequences, never clocks. */
  episodeAt: Record<string, number>;
  /** agentId → when the current wait for a human began, as the Host or else
   *  this window saw it. Absent while no wait is under way or its start is
   *  not known. */
  waitingSince: Record<string, number>;
  /** Questions this computer's backend lets the person answer for a reader. */
  waitingReviews: readonly WaitingReview[];
  appWrites: readonly AppWriteRequest[];
  /** The Agents whose open request is still their lead's to answer
   *  (`leadAnswersUntil`), so it needs no person yet. */
  waitsForLead: Record<string, true>;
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
  recoveryResumesOn: Record<string, Provider>;
  /** agentId → the passing fault that wait follows, when one does. */
  recoveryFaults: Readonly<Record<string, RecoveryFault>>;
  recoveryFaultsOver: Readonly<Record<string, RecoveryFaultOver | null>>;
  /** agentId → the terminal in which its backend's recovery moves its
   *  expired sign-in; the state model reads it. */
  signedOutSwitches: AgentRecoveryFacts["signedOutSwitches"];
  /** The Agents whose recovery facts this window does not know yet; a
   *  sign-out episode waits for them before it calls anyone. */
  recoveryUnknown: AgentRecoveryFacts["unknown"];
  /** agentId → why its backend's recovery keeps the waiting Agent on its
   *  own account, as that backend last reported. */
  recoveryHeld: Record<string, RecoveryHold>;
  movesHeldForText: Record<string, true>;
  /** agentId → whether recovery keeps the Agent on its account, as its
   *  backend last listed; absent while that is not known. */
  recoveryKept: Record<string, boolean>;
  limitMoves: readonly LimitMove[];
  limitRecovery: NonNullable<AgentRecoveryFacts["limitRecovery"]>;
  /** agentId → the terminal limit episode that stopped the Agent, as its
   *  backend last listed, while nothing continues it. */
  recoveryLimits: Record<string, RecoveryLimitReached>;
  /** agentId → the limit that stopped a Chat Agent, for the phone's rows and
   *  for this app's card of that failure. */
  chatLimits: Record<string, RecoveryLimitReached>;
  /** agentId → the terminal limit episode whose reset its wait is for, so a
   *  wait left over from an earlier stop never names a newer one's reason. */
  waitedLimits: Record<string, RecoveryLimitReached>;
  /** agentId → since when it rests, as its backend last listed. */
  restingSince: Record<string, number>;
  /** The resting Agents whose last turn failed; the attention watcher reads
   *  it, so they keep the state of that failure. */
  restingAfterFailure: Record<string, RestingAfterFailure>;
  /** agentId → waiting `dure turn` summary (program basename, count ahead,
   *  queue start), as its owning backend last listed. */
  heavyTurnWaits: Record<string, HeavyTurnWait>;
  /** Recovery wait runtime only — the merged facts of every backend. Equal
   *  content keeps the previous records, so readers keyed on them hold. */
  setRecoveryFacts: (facts: AgentRecoveryFacts) => void;
  /** watcher 전용 — 해석 결과를 한 번의 set으로 반영한다. */
  applyAttentionResolution: (update: {
    displayStates: Record<string, AgentDisplayState>;
    bumps: readonly AttentionBump[];
    consumedArms: readonly string[];
    waitingSince?: Record<string, number>;
    waitsForLead?: Record<string, true>;
    switchingAccount?: Record<string, true>;
    turns?: Record<string, AgentTurns>;
  }) => void;
  /** The person saw the Agent: its turns are read through the newest one
   *  the watcher read. */
  ack: (agentId: string) => void;
  /** Read mark runtime only — what the Agents' backends hold, each Agent's
   *  marks whole. A mark never reads less than before. */
  setReadMarks: (reported: ReadonlyMap<string, AgentReadMarks>) => void;
  /** Read mark runtime only — these Agents' backends no longer say. */
  forgetReadMarks: (agentIds: readonly string[]) => void;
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

/** Each parsed entry as one value to compare: every read parses them anew. */
function contentKeys(entries: Readonly<Record<string, unknown>>): Record<string, string> {
  return Object.fromEntries(Object.entries(entries).map(([id, entry]) => [id, JSON.stringify(entry)]));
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

function sameLimitReached(
  left: RecoveryLimitReached | undefined,
  right: RecoveryLimitReached | undefined,
): boolean {
  return (
    left !== undefined &&
    right !== undefined &&
    left.agentId === right.agentId &&
    left.terminalEpoch === right.terminalEpoch &&
    left.attentionId === right.attentionId &&
    left.resetsAtMs === right.resetsAtMs
  );
}

/** Preserves object references for unchanged `recoveryLimits` and
 * the other lists' entries so per-agent selectors and `shallow` projections do not
 * invalidate unrelated agents when another agent enters or leaves the list. */
function stabilizeLimitsReached(
  previous: Readonly<Record<string, RecoveryLimitReached>>,
  next: Readonly<Record<string, RecoveryLimitReached>>,
): Record<string, RecoveryLimitReached> | undefined {
  const keys = Object.keys(next);
  let changed = keys.length !== Object.keys(previous).length;
  const merged: Record<string, RecoveryLimitReached> = {};
  for (const key of keys) {
    const prev = previous[key];
    if (sameLimitReached(prev, next[key])) {
      merged[key] = prev;
    } else {
      changed = true;
      merged[key] = next[key];
    }
  }
  return changed ? merged : undefined;
}

function sameHeavyTurnWaits(
  left: Readonly<Record<string, HeavyTurnWait>>,
  right: Readonly<Record<string, HeavyTurnWait>>,
): boolean {
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every((key) => sameHeavyTurnWait(left[key], right[key]))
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
  turns: {},
  readMarks: {},
  readMarksKnown: {},
  watchedFinishes: {},
  episodeKinds: {},
  episodeIds: {},
  episodeAt: {},
  waitingSince: {},
  waitingReviews: [],
  appWrites: [],
  waitsForLead: {},
  displayStates: {},
  switchingAccount: {},
  armedCompletions: {},
  recoveryWaits: {},
  recoveryResumesOn: {},
  recoveryFaults: {},
  recoveryFaultsOver: {},
  signedOutSwitches: {},
  recoveryUnknown: {},
  recoveryHeld: {},
  movesHeldForText: {},
  recoveryKept: {},
  limitMoves: [],
  limitRecovery: {},
  recoveryLimits: {},
  chatLimits: {},
  waitedLimits: {},
  restingSince: {},
  restingAfterFailure: {},
  heavyTurnWaits: {},
  setRecoveryFacts: ({
    waits,
    signedOutSwitches,
    unknown,
    held = {},
    movesHeldForText = {},
    kept = {},
    limitsReached = {},
    chatLimits = {},
    waitedLimits = {},
    resumesOn = {},
    faults = {},
    faultsOver = {},
    limitMoves = [],
    limitRecovery = {},
    restingSince = {},
    restingAfterFailure = {},
    heavyTurnWaits = {},
  }) =>
    set((s) => {
      const next: Partial<AgentAttentionStore> = {};
      if (s.limitMoves.length !== limitMoves.length ||
          limitMoves.some((offer, i) => offer !== s.limitMoves[i])) next.limitMoves = limitMoves;
      if (!sameRecord(contentKeys(s.limitRecovery), contentKeys(limitRecovery))) next.limitRecovery = limitRecovery;
      if (!sameRecord(s.recoveryWaits, waits)) next.recoveryWaits = waits;
      if (!sameRecord(s.recoveryResumesOn, resumesOn)) next.recoveryResumesOn = resumesOn;
      if (!sameRecord(contentKeys(s.recoveryFaults), contentKeys(faults))) next.recoveryFaults = faults;
      if (!sameRecord(contentKeys(s.recoveryFaultsOver), contentKeys(faultsOver)))
        next.recoveryFaultsOver = faultsOver;
      if (!sameSignedOutSwitches(s.signedOutSwitches, signedOutSwitches)) {
        next.signedOutSwitches = signedOutSwitches;
      }
      if (!sameRecord(s.recoveryUnknown, unknown)) next.recoveryUnknown = unknown;
      if (!sameRecord(s.recoveryHeld, held)) next.recoveryHeld = held;
      if (!sameRecord(s.movesHeldForText, movesHeldForText)) next.movesHeldForText = movesHeldForText;
      if (!sameRecord(s.recoveryKept, kept)) next.recoveryKept = kept;
      const nextLimits = stabilizeLimitsReached(s.recoveryLimits, limitsReached);
      if (nextLimits) {
        next.recoveryLimits = nextLimits;
      }
      const nextChatLimits = stabilizeLimitsReached(s.chatLimits, chatLimits);
      if (nextChatLimits) next.chatLimits = nextChatLimits;
      const nextWaitedLimits = stabilizeLimitsReached(s.waitedLimits, waitedLimits);
      if (nextWaitedLimits) next.waitedLimits = nextWaitedLimits;
      if (!sameRecord(s.restingSince, restingSince)) next.restingSince = restingSince;
      if (!sameRecord(s.restingAfterFailure, restingAfterFailure)) next.restingAfterFailure = restingAfterFailure;
      if (!sameHeavyTurnWaits(s.heavyTurnWaits, heavyTurnWaits)) next.heavyTurnWaits = heavyTurnWaits;
      return Object.keys(next).length === 0 ? s : next;
    }),
  applyAttentionResolution: ({
    displayStates,
    bumps,
    consumedArms,
    waitingSince,
    waitsForLead,
    switchingAccount,
    turns,
  }) =>
    set((s) => {
      const next: Partial<AgentAttentionStore> = { displayStates };
      if (waitingSince) next.waitingSince = waitingSince;
      if (waitsForLead) next.waitsForLead = waitsForLead;
      if (switchingAccount) next.switchingAccount = switchingAccount;
      if (turns) {
        next.turns = turns;
        // A new Host shows the result its Agent last finished: read or
        // unread at the end of the count before, it stays so here.
        let readMarks = s.readMarks;
        let watchedFinishes = s.watchedFinishes;
        for (const [agentId, counted] of Object.entries(turns)) {
          const before = s.turns[agentId];
          const watched = carriedWatchedCount(
            watchedFinishes[agentId],
            readMarks[agentId],
            before,
            counted,
          );
          if (watched && watched !== watchedFinishes[agentId]) {
            watchedFinishes = { ...watchedFinishes, [agentId]: watched };
          }
          const marks = withCarriedReadMark(readMarks[agentId], before, counted);
          if (marks && marks !== readMarks[agentId]) {
            readMarks = { ...readMarks, [agentId]: marks };
          }
        }
        if (readMarks !== s.readMarks) next.readMarks = readMarks;
        if (watchedFinishes !== s.watchedFinishes) {
          next.watchedFinishes = watchedFinishes;
        }
      }
      if (bumps.length > 0) {
        const episodes = { ...s.episodes };
        const episodeKinds = { ...s.episodeKinds };
        const episodeIds = { ...s.episodeIds };
        const episodeAt = { ...s.episodeAt };
        let watchedFinishes = next.watchedFinishes ?? s.watchedFinishes;
        for (const bump of bumps) {
          // A turn this window watched finish counts as a result in its
          // count even before anyone marks the count.
          const finishedIn =
            bump.kind === "done"
              ? (turns ?? s.turns)[bump.agentId]?.terminalEpoch
              : undefined;
          if (finishedIn && watchedFinishes[bump.agentId] !== finishedIn) {
            watchedFinishes = { ...watchedFinishes, [bump.agentId]: finishedIn };
          }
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
        if (watchedFinishes !== (next.watchedFinishes ?? s.watchedFinishes)) {
          next.watchedFinishes = watchedFinishes;
        }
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
      const turns = s.turns[agentId];
      const marks =
        turns &&
        withReadThrough(s.readMarks[agentId], turns.terminalEpoch, turns.completed);
      return marks && marks !== s.readMarks[agentId]
        ? { readMarks: { ...s.readMarks, [agentId]: marks } }
        : s;
    }),
  setReadMarks: (reported) =>
    set((s) => {
      let readMarks = s.readMarks;
      let readMarksKnown = s.readMarksKnown;
      for (const [agentId, marks] of reported) {
        const merged = withReadMarks(readMarks[agentId], marks);
        if (merged && merged !== readMarks[agentId]) {
          readMarks = { ...readMarks, [agentId]: merged };
        }
        if (!readMarksKnown[agentId]) {
          readMarksKnown = { ...readMarksKnown, [agentId]: true };
        }
      }
      return readMarks === s.readMarks && readMarksKnown === s.readMarksKnown
        ? s
        : { readMarks, readMarksKnown };
    }),
  forgetReadMarks: (agentIds) =>
    set((s) => {
      const known = agentIds.filter((agentId) => s.readMarksKnown[agentId]);
      if (known.length === 0) return s;
      const readMarksKnown = { ...s.readMarksKnown };
      for (const agentId of known) delete readMarksKnown[agentId];
      return { readMarksKnown };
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
        turns: filterKeys(s.turns, aliveAgentIds),
        readMarks: filterKeys(s.readMarks, aliveAgentIds),
        readMarksKnown: filterKeys(s.readMarksKnown, aliveAgentIds),
        watchedFinishes: filterKeys(s.watchedFinishes, aliveAgentIds),
        episodeKinds: filterKeys(s.episodeKinds, aliveAgentIds),
        episodeIds: filterKeys(s.episodeIds, aliveAgentIds),
        episodeAt: filterKeys(s.episodeAt, aliveAgentIds),
        waitingSince: filterKeys(s.waitingSince, aliveAgentIds),
        waitsForLead: filterKeys(s.waitsForLead, aliveAgentIds),
        displayStates: filterKeys(s.displayStates, aliveAgentIds),
        switchingAccount: filterKeys(s.switchingAccount, aliveAgentIds),
        limitRecovery: filterKeys(s.limitRecovery, aliveAgentIds),
        recoveryWaits: filterKeys(s.recoveryWaits, aliveAgentIds),
        recoveryResumesOn: filterKeys(s.recoveryResumesOn, aliveAgentIds),
        recoveryFaults: filterKeys(s.recoveryFaults, aliveAgentIds),
        recoveryFaultsOver: filterKeys(s.recoveryFaultsOver, aliveAgentIds),
        signedOutSwitches: filterKeys(s.signedOutSwitches, aliveAgentIds),
        recoveryUnknown: filterKeys(s.recoveryUnknown, aliveAgentIds),
        recoveryHeld: filterKeys(s.recoveryHeld, aliveAgentIds),
        movesHeldForText: filterKeys(s.movesHeldForText, aliveAgentIds),
        recoveryKept: filterKeys(s.recoveryKept, aliveAgentIds),
        recoveryLimits: filterKeys(s.recoveryLimits, aliveAgentIds),
        chatLimits: filterKeys(s.chatLimits, aliveAgentIds),
        waitedLimits: filterKeys(s.waitedLimits, aliveAgentIds),
        restingSince: filterKeys(s.restingSince, aliveAgentIds),
        restingAfterFailure: filterKeys(s.restingAfterFailure, aliveAgentIds),
        heavyTurnWaits: filterKeys(s.heavyTurnWaits, aliveAgentIds),
      };
      const unchanged = (Object.keys(next) as (keyof typeof next)[]).every(
        (key) => Object.keys(next[key]).length === Object.keys(s[key]).length,
      );
      return unchanged ? s : next;
    }),
}));

type ListedFacts = Pick<
	ReturnType<typeof useAgentAttention.getState>,
	| "displayStates"
	| "restingSince"
	| "restingAfterFailure"
	| "recoveryUnknown"
	| "waitsForLead"
	| "heavyTurnWaits"
	| "recoveryWaits"
	| "recoveryFaults"
>;
let listed: (ListedFacts & { readonly states: ListedFacts["displayStates"] }) | undefined;

/** Each Agent's state for a list that puts ended ones away: one that its
 * backend put to rest (#3928) counts as idle there, since a message wakes it,
 * or as failed when its last turn did, and an exit counts as one only once its backend said whether it rests.
 * One whose request is still its lead's to answer waits, for nobody here.
 * One at its prompt waiting in line for a heavy command (#4860) counts as working
 * unless it is resting or waiting on automatic recovery.
 * Same facts, same map, so a store selector can return it. */
export function listedDisplayStates(facts: ListedFacts): ListedFacts["displayStates"] {
	const {
		displayStates,
		restingSince,
		restingAfterFailure,
		recoveryUnknown,
		waitsForLead,
		heavyTurnWaits,
		recoveryWaits,
		recoveryFaults,
	} = facts;
	if (
		listed?.displayStates !== displayStates ||
		listed.restingSince !== restingSince ||
		listed.restingAfterFailure !== restingAfterFailure ||
		listed.recoveryUnknown !== recoveryUnknown ||
		listed.waitsForLead !== waitsForLead ||
		listed.heavyTurnWaits !== heavyTurnWaits ||
		listed.recoveryWaits !== recoveryWaits ||
		listed.recoveryFaults !== recoveryFaults
	) {
		const states = { ...displayStates };
		for (const agentId of Object.keys(recoveryUnknown))
			if (states[agentId] === "exited") states[agentId] = "unknown";
		for (const [agentId, since] of Object.entries(restingSince))
			states[agentId] = restingMarkState(shownAgentState(states[agentId] ?? "unknown", restingAfterFailure[agentId]), since);
		for (const agentId of Object.keys(waitsForLead)) states[agentId] = "waiting";
		for (const agentId of Object.keys(heavyTurnWaits)) {
			if (
				states[agentId] === "waiting" &&
				restingSince[agentId] === undefined &&
				recoveryWaits[agentId] === undefined &&
				recoveryFaults[agentId] === undefined &&
				waitsForLead[agentId] !== true
			) {
				states[agentId] = "working";
			}
		}
		listed = {
			displayStates,
			restingSince,
			restingAfterFailure,
			recoveryUnknown,
			waitsForLead,
			heavyTurnWaits,
			recoveryWaits,
			recoveryFaults,
			states,
		};
	}
	return listed.states;
}

/** Whether the Agent has a result nobody has read (`resultUnread`). A wait
 *  for a person is not one: it stays open until it is answered, and its own
 *  state says so. */
export function isAgentUnread(facts: AgentReadFacts, agentId: string): boolean {
  return resultUnread(
    facts.turns[agentId],
    facts.readMarks[agentId],
    facts.watchedFinishes[agentId],
  );
}

useAgentAttention.subscribe(() => {
	pageWork.counts["write.agentAttention"]++;
});
