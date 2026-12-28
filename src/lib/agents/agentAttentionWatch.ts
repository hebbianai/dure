// attention 전이의 단일 감지자 (§B-② v2).
//
// 표시 상태 해석을 에이전트별로 한 곳에서 수행하고,
// 해석 "결과"의 전이에만 isAttentionTransition을 적용해 에피소드를 만든다.
// 생산자가 하나라서: 훅 Stop과 휴리스틱 quiet-edge가 같은 턴에 이중 에피소드를
// 못 만들고(전이 없음), attention=error도 blocked 전이로 자연히 잡히고,
// attentionId 재사용/누락(dedupe 키 함정)이 아예 개입하지 않는다.
//
// 알림 분류(kind)는 전이 시점에 tier 원본(hmux.attention 등)으로 확정해
// 에피소드에 싣는다 — 전달 시점 재해석은 훅 working 힌트가 완료 알림을
// 삼키는 원인이었다.

import { useStore } from "@/store";
import {
  type AttentionBump,
  useAgentAttention,
} from "@/lib/agents/agentAttentionStore";
import type { AgentTurns } from "@/lib/agents/agentReadMarks";
import { onlyPersonResolves } from "@/lib/agents/inputReason";
import { leadAnswersUntil, waitsForPerson } from "@/lib/agents/needsPerson";
import { agentRecoveryBackendProfileId, refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { createErrorUsageCheck } from "@/lib/agents/errorUsageCheck";
import { runReportsToOf } from "@/lib/agents/relations/agentRelationFacts";
import {
  type AgentDisplayState,
  type AgentTierInputs,
  attentionEquivalentState,
  isAttentionTransition,
  isFailedDisplayState,
  hostActivityDisplayState,
  PERSON_WAIT_EPISODES,
  resolveAgentState,
  SIGN_OUT_RECOVERY_GRACE_MS,
  dialogHeld,
  faultHeld,
  faultLeft,
  faultOutcome,
  signOutRecovery,
} from "@/lib/agents/agentStateModel";
import { structuredAgentTierInputs } from "@/lib/agents/structuredAgentRuntime";
import { agentSeatKey } from "@/lib/hub/sidebarLayout";
import { managedLocalRuntimeLiveness } from "@/lib/terminal/hmuxManagedAttachConcurrency";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { Agent } from "@/types";

export interface AgentAttentionSource {
  agentId: string;
  sessionId: string;
  /** The key phones know the agent by, which names its events. The backend's
   *  own watch names the same event alike, so a phone is told it once. */
  seatKey: string;
  tiers: AgentTierInputs;
  /** This window has not heard from the agent's backend yet, so whether its
   *  recovery moves a sign-out is not known. */
  recoveryUnknown?: true;
  /** The listed agent that started this one and is told of its requests.
   *  `resting`: its session may have ended, and a message wakes it. */
  lead?: { readonly agentId: string; readonly resting: boolean };
}

/** An open request of an agent with a lead, and since when it is open: as
 *  its Host says, or else as this window first saw it. */
export interface LeadRequestSighting {
  readonly request: string;
  readonly beganAtMs: number;
}

/** How soon the lists are read again while a failed turn waits for what its
 *  backend says of it: its first wait may be over in 15 seconds. */
const FAULT_READ_MS = 5_000;

/** The Host's current sign-out or failed turn, and since when this window has
 *  watched it. */
export interface EpisodeSighting {
  readonly episode: string;
  readonly sinceMs?: number;
  /** The failed turn was shown as one, so it isn't held back any more. */
  readonly shown?: true;
  /** Since when this window knows the agent was told to go on after it. */
  readonly toldAtMs?: number;
}

export interface AttentionResolution {
  displayStates: Record<string, AgentDisplayState>;
  /** The agents that read connecting because their backend's recovery is
   *  moving their expired sign-in to another account; their rows say so. */
  switchingAccount: Record<string, true>;
  bumps: AttentionBump[];
  consumedArms: string[];
  /** The agents whose sign-out or failed turn waits for their recovery facts:
   *  the next round still compares them with what they read before it. */
  heldEpisodes: string[];
  /** The agents whose failed turn waits for what their backend says of it. */
  faultsHeld: string[];
  /** agentId → the sign-out or failed turn this window watches (next round's
   *  input). */
  episodesSeen: Map<string, EpisodeSighting>;
  /** The agents whose open request is still their lead's to answer. Its
   *  episode opens once that time is over; one answered before opens none. */
  waitsForLead: Record<string, true>;
  /** agentId → the open request this window watches (next round's input). */
  leadRequestsSeen: Map<string, LeadRequestSighting>;
  /** When the earliest of these ends, so the agent is read again then
   *  without anything else changing: a grace for a sign-out recovery has not
   *  taken, or a lead's time to answer. */
  recheckAtMs?: number;
  /** agentId → 마지막으로 에피소드를 만든 승인 신호 서명 (다음 라운드 입력) */
  approvalSignatures: Map<string, string>;
  /** agentId → 마지막으로 관측한 host 완료 카운터 (다음 라운드 입력) */
  turnCompletedCounts: Map<string, string>;
  /** agentId → the count its runtime numbers its finished turns in now and
   *  how many it finished there, as this round reads them: what the person
   *  reads through when they look at the agent. */
  turns: Record<string, AgentTurns>;
  /** agentId → when the current wait for a human began, as its Host or else
   *  this window saw it (next round's input). Absent when the wait began unobserved. Presentation
   *  only — ordering and an elapsed label; unread stays on the monotonic
   *  episode sequence. */
  waitingSince: Map<string, number>;
}

/** The episode a wait for a person opens, by what the state model resolved:
 * an approval or a failed turn, a question, or a sign-in. The notifier and
 * the phone push key on it. */
const PERSON_WAIT_EPISODE_KIND: Readonly<
  Partial<Record<AgentDisplayState, Exclude<AttentionBump["kind"], "done">>>
> = {
  blocked: "approval",
  error: "failure",
  limit: "failure",
  input: "input",
  signedOut: "signIn",
};

/** 순수 코어: 이전 표시 상태 + 이번 원료 → 새 표시 상태와 에피소드 목록.
 *
 *  bump 정책 (기존 UX 보존 + 결함 수정):
 *  - Entering a wait for a person opens an episode of its family
 *    (PERSON_WAIT_EPISODES): blocked/input/error, or signedOut on its own.
 *    Moving between families (an approval, then a sign-out) is a new
 *    episode; within one, a re-entry while the same signal (서명) is pending
 *    (휴리스틱 working 플랩) bumps once. 사용자가 입력하면(armed) 서명이
 *    리셋돼 다음 대기는 다시 알린다. The kind comes from
 *    PERSON_WAIT_EPISODE_KIND, which distinguishes a failure from an approval.
 *  - host 완료 카운터(turnCompletedCount) 증가: 항상 bump (kind done) + armed
 *    소비. 표시 삼중항이 그대로인 no-op 완료(waiting→waiting)도 카운터
 *    증가로 잡힌다. blocked 전이는 별개 사건이라 그대로 bump된다. 카운터
 *    감소(새 provider epoch)는 기준선 재설정이며 에피소드가 아니다.
 *  - presentation-only working/waiting transitions never create completion.
 *  - exited 도달: 에피소드 없음 + 남은 arm 폐기 — 죽은 사이클의 arm이
 *    재접속 리플레이에서 유령 완료 알림을 만들지 않게 한다.
 *  - 첫 관측(prev 없음): 기준선만 잡는다. 단 baseline이 아닌 라운드(운영 중
 *    adopt/spawn)에 이미 blocked인 세션은 이 사용자에게 새 attention이므로
 *    bump한다.
 */
export function deriveAttentionResolution(
  previousDisplay: ReadonlyMap<string, AgentDisplayState>,
  sources: readonly AgentAttentionSource[],
  armed: Readonly<Record<string, true>>,
  options?: {
    /** watcher 설치 직후 첫 라운드 — 전부 기준선 처리 (부팅 리플레이 억제) */
    baseline?: boolean;
    /** 직전 라운드까지의 승인 신호 서명 */
    approvalSignatures?: ReadonlyMap<string, string>;
    /** 직전 라운드까지 관측한 host 완료 카운터 */
    turnCompletedCounts?: ReadonlyMap<string, string>;
    /** 직전 라운드까지의 대기 시작 관측 */
    waitingSince?: ReadonlyMap<string, number>;
    /** The sign-outs and failed turns this window watched up to the last
     *  round. */
    episodesSeen?: ReadonlyMap<string, EpisodeSighting>;
    /** The agents' open requests this window watched up to the last round. */
    leadRequestsSeen?: ReadonlyMap<string, LeadRequestSighting>;
    /** Each agent's turn count as the last round read it. */
    turns?: Readonly<Record<string, AgentTurns>>;
    /** Wall-clock time of this round, stamped on episodes it sees happen. */
    nowMs?: number;
  },
): AttentionResolution {
  const displayStates: Record<string, AgentDisplayState> = {};
  const switchingAccount: Record<string, true> = {};
  const turns: Record<string, AgentTurns> = {};
  const bumps: AttentionBump[] = [];
  const consumedArms: string[] = [];
  const heldEpisodes: string[] = [];
  const episodesSeen = new Map<string, EpisodeSighting>();
  const waitsForLead: Record<string, true> = {};
  const leadRequestsSeen = new Map<string, LeadRequestSighting>();
  const sourcesById = new Map(sources.map((source) => [source.agentId, source]));
  const faultsHeld: string[] = [];
  let recheckAtMs: number | undefined;
  const recheckAt = (atMs: number) => {
    recheckAtMs = Math.min(recheckAtMs ?? atMs, atMs);
  };
  const remainingArms = { ...armed };
  const approvalSignatures = new Map(options?.approvalSignatures ?? []);
  const turnCompletedCounts = new Map(options?.turnCompletedCounts ?? []);
  const waitingSince = new Map(options?.waitingSince ?? []);
  const nowMs = options?.nowMs;
  for (const source of sources) {
    const seen = episodeSighting(
      source.tiers,
      options?.episodesSeen?.get(source.agentId),
      nowMs,
    );
    const told = seen && faultOutcome(source.tiers) === "went_on";
    const sighting = told ? { ...seen, toldAtMs: seen.toldAtMs ?? nowMs } : seen;
    if (sighting) episodesSeen.set(source.agentId, sighting);
    const tiers =
      sighting?.sinceMs !== undefined && nowMs !== undefined
        ? {
            ...source.tiers,
            episodeAgeMs:
              told && sighting.toldAtMs !== undefined
                ? nowMs - sighting.toldAtMs
                : sighting.shown
                  ? Infinity
                  : nowMs - sighting.sinceMs,
          }
        : source.tiers;
    const next = resolveAgentState(tiers);
    displayStates[source.agentId] = next;
    // A reading that drops out for a moment keeps the count it showed, as
    // the completion counter does.
    const counted = agentTurns(source) ?? options?.turns?.[source.agentId];
    if (counted) turns[source.agentId] = counted;
    // The display state decides: an agent read as exited or unobserved says
    // nothing about a move.
    const recovery = next === "connecting" ? signOutRecovery(tiers) : undefined;
    if (recovery) switchingAccount[source.agentId] = true;
    // A move recovery promised but has not taken lasts one grace: the agent
    // is read again as it ends, and calls a person if still not taken.
    if (recovery === "promised" && sighting?.sinceMs !== undefined) {
      recheckAt(sighting.sinceMs + SIGN_OUT_RECOVERY_GRACE_MS);
    }
    if (nowMs !== undefined && next === "waiting" && tiers.continuesAtMs === undefined && faultHeld(tiers)) {
      faultsHeld.push(source.agentId);
      recheckAt(nowMs + FAULT_READ_MS);
    }
    // A failure and an approval share the wait's lifetime. The original
    // display state above still decides what the notification says.
    const episode = attentionEquivalentState(next);
    const prev = previousDisplay.get(source.agentId);
    // An episode happens "now" only when this window watched the agent live
    // up to it. After a first sighting, an unobserved stretch or the
    // unobserved default, it may have happened long before — its time stays
    // unknown rather than reading "just now".
    const observedAtMs =
      prev !== undefined &&
      LIVE_EPISODE_STATES.has(attentionEquivalentState(prev))
        ? nowMs
        : undefined;
    // host 완료 카운터 — tier가 잠시 빠져도(관찰자 재접속) 이전 값을 유지해
    // 짧은 공백 사이의 완료를 잃지 않는다. 첫 관측은 기준선(에피소드 없음),
    // 감소(새 provider epoch)도 기준선 재설정이다.
    const reportedCount = source.tiers.hmux?.turnCompletedCount;
    const previousCount = turnCompletedCounts.get(source.agentId);
    if (reportedCount !== undefined) {
      turnCompletedCounts.set(source.agentId, reportedCount);
    }
    const completionIncrement =
      !options?.baseline &&
      reportedCount !== undefined &&
      previousCount !== undefined &&
      decimalGreaterThan(reportedCount, previousCount);
    const dropArm = () => {
      if (!remainingArms[source.sessionId]) return false;
      delete remainingArms[source.sessionId];
      consumedArms.push(source.sessionId);
      return true;
    };
    // 승인 서명 수명: 프롬프트가 해소된 상태(waiting/exited/connecting)에
    // 도달하면 리셋. working 인터루드(출력 플랩)에는 유지해 재알림을 막는다.
    // 대기 시작 시각은 같은 서명과 수명을 같이한다 — 같은 프롬프트의 플랩은
    // 시작을 지키고, 새 blocked 에피소드만 다시 잰다(아래 bump 지점).
    if (!PERSON_WAIT_EPISODES.has(episode) && episode !== "working" && episode !== "unknown") {
      approvalSignatures.delete(source.agentId);
      // An Agent whose last turn failed keeps its time while it rests: its
      // person is needed since then (#3928). A wait after it begins anew.
      const failedBefore = isFailedDisplayState(prev) || prev === "exited";
      if (episode !== "exited" || !failedBefore) waitingSince.delete(source.agentId);
    }
    const leadRequest = leadRequestSighting(
      source,
      next,
      options?.leadRequestsSeen?.get(source.agentId),
      nowMs,
      observedAtMs,
    );
    if (leadRequest) leadRequestsSeen.set(source.agentId, leadRequest);
    const beginWait = () => {
      const beganAtMs = leadRequest?.beganAtMs ?? observedAtMs;
      if (beganAtMs === undefined) waitingSince.delete(source.agentId);
      else waitingSince.set(source.agentId, beganAtMs);
    };
    if (episode === "exited") {
      dropArm();
      continue;
    }
    // 카운터 증가 = 턴 완료 에피소드. 훅 done 진입과 동일하게 항상 bump하고
    // armed와 무관하다 — armed는 소비만 한다(유령 완료 알림 방지용 arm 정리).
    if (completionIncrement) {
      dropArm();
      bumps.push({
        agentId: source.agentId,
        kind: "done",
        ...optionalEventId(stableHostEventId(source, "turn", reportedCount)),
        ...optionalObservedAt(observedAtMs),
      });
    }
    // Whether recovery moves this sign-out, goes on after this failure, or
    // classifies this terminal dialog as a usage limit (#4724), is not known
    // yet: its episode waits for the facts, so what they show a moment later
    // calls nobody. Only the episode waits; the display already reads it. A
    // baseline round opens no episode anyway.
    const isTerminalDialog =
      next === "input" && tiers.hmux?.inputReason === "terminal_dialog";
    const holdingDialog =
      !options?.baseline &&
      isTerminalDialog &&
      nowMs !== undefined &&
      dialogHeld(tiers);
    const undecided =
      next === "signedOut" ||
      (next === "error" && tiers.hmux?.turnFailure === "provider_error") ||
      isTerminalDialog;
    if ((!options?.baseline && undecided && source.recoveryUnknown) || holdingDialog) {
      if (holdingDialog && nowMs !== undefined) {
        faultsHeld.push(source.agentId);
        recheckAt(nowMs + FAULT_READ_MS);
      }
      heldEpisodes.push(source.agentId);
      continue;
    }
    if (isFailedDisplayState(next) && sighting) episodesSeen.set(source.agentId, { ...sighting, shown: true });
    // Its lead answers first: the person is called once the lead had its
    // time, also when this window opened while the request was open. A
    // request the person was called for stays theirs.
    const called = approvalSignatures.get(source.agentId) === leadRequest?.request;
    const lead = source.lead && sourcesById.get(source.lead.agentId);
    const untilMs =
      leadRequest && !called
        ? leadAnswersUntil({
            displayState: next,
            onlyPerson:
              onlyPersonResolves(source.tiers.hmux?.inputReason) ||
              source.tiers.hmux?.startupGate !== undefined,
            beganAtMs: leadRequest.beganAtMs,
            ...(source.lead && lead
              ? {
                  lead: {
                    displayState: resolveAgentState(lead.tiers),
                    resting: source.lead.resting,
                  },
                }
              : {}),
          })
        : undefined;
    if (untilMs !== undefined && nowMs !== undefined && nowMs < untilMs) {
      waitsForLead[source.agentId] = true;
      recheckAt(untilMs);
      continue;
    }
    // The person left it stopped there: they know.
    if (next === "error" && faultLeft(tiers)) continue;
    if (prev === undefined) {
      // 운영 중 새로 관측된 세션이 이미 승인 대기면 새 attention이다.
      const kind = PERSON_WAIT_EPISODE_KIND[next];
      if (!options?.baseline && kind) {
        approvalSignatures.set(source.agentId, blockedSignature(source));
        beginWait();
        bumps.push({
          agentId: source.agentId,
          kind,
          ...optionalEventId(
            stableHostEventId(source, "attention", source.tiers.hmux?.attentionId),
          ),
        });
      }
      continue;
    }
    // The Host's wait for a dialog in the terminal stands in for a report
    // the provider never made. An approval the provider then reports is the
    // prompt itself, often the next dialog the program drew: it is its own
    // episode and is announced, not folded into that wait.
    const replacesTerminalDialog =
      episode === "blocked" &&
      source.tiers.hmux?.attention === "approval_required" &&
      approvalSignatures.get(source.agentId)?.endsWith(TERMINAL_DIALOG_SIGNATURE) === true;
    if (!replacesTerminalDialog && !isAttentionTransition(prev, next)) continue;
    const kind = PERSON_WAIT_EPISODE_KIND[next];
    if (kind) {
      const signature = blockedSignature(source);
      // 사용자 입력(armed)은 서명을 무효화한다 — 입력 후의 승인은 새 사건.
      const staleSignature =
        !remainingArms[source.sessionId] &&
        approvalSignatures.get(source.agentId) === signature;
      if (staleSignature) continue;
      approvalSignatures.set(source.agentId, signature);
      beginWait();
      if (kind === "input" || kind === "signIn") dropArm();
      bumps.push({
        agentId: source.agentId,
        kind,
        ...optionalEventId(
          stableHostEventId(source, "attention", source.tiers.hmux?.attentionId),
        ),
        ...optionalObservedAt(observedAtMs),
      });
    }
  }
  // 사라진 에이전트의 카운터 기준선 정리 — previousDisplay 청소와 같은 수명.
  for (const agentId of [...turnCompletedCounts.keys()]) {
    if (!(agentId in displayStates)) turnCompletedCounts.delete(agentId);
  }
  for (const agentId of [...waitingSince.keys()]) {
    if (!(agentId in displayStates)) waitingSince.delete(agentId);
  }
  return {
    displayStates,
    switchingAccount,
    bumps,
    consumedArms,
    heldEpisodes,
    faultsHeld,
    episodesSeen,
    waitsForLead,
    leadRequestsSeen,
    ...(recheckAtMs === undefined ? {} : { recheckAtMs }),
    approvalSignatures,
    turnCompletedCounts,
    turns,
    waitingSince,
  };
}

/** The count the agent's runtime numbers its finished turns in, and how many
 *  it finished there, while its reading names both. */
function agentTurns(source: AgentAttentionSource): AgentTurns | undefined {
  const hmux = source.tiers.hmux;
  const completed = Number(hmux?.turnCompletedCount);
  return hmux?.terminalEpoch && Number.isSafeInteger(completed) && completed >= 0
    ? { terminalEpoch: hmux.terminalEpoch, completed }
    : undefined;
}

function sameTurns(
  left: Readonly<Record<string, AgentTurns>>,
  right: Readonly<Record<string, AgentTurns>>,
): boolean {
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every(
      (agentId) =>
        left[agentId].terminalEpoch === right[agentId]?.terminalEpoch &&
        left[agentId].completed === right[agentId]?.completed,
    )
  );
}

const EPISODE_STATES: ReadonlySet<AgentDisplayState> = new Set(["signedOut", "error", "limit"]);

/** The sign-out or failed turn the agent's running Host reports, kept from
 *  the round this window first saw it. */
function episodeSighting(
  tiers: AgentTierInputs,
  previous: EpisodeSighting | undefined,
  nowMs: number | undefined,
): EpisodeSighting | undefined {
  const hmux = tiers.hmux;
  if (hmux?.lifecycle !== "running" || hmux.attentionId === undefined) {
    return undefined;
  }
  const tracked =
    EPISODE_STATES.has(hostActivityDisplayState(hmux)) ||
    (hmux.attention === "input_required" &&
      hmux.inputReason === "terminal_dialog");
  if (!tracked) {
    return undefined;
  }
  const episode = `${hmux.terminalEpoch ?? ""}\n${hmux.attentionId}`;
  if (previous?.episode === episode) return previous;
  return nowMs === undefined ? { episode } : { episode, sinceMs: nowMs };
}

/** The open request of an agent with a lead. A new request is a new
 *  attention, so each has its own time: the moment this window saw it begin,
 *  or for one already open then, what its Host says, whose clock may differ
 *  from this computer's. One its Host doesn't date (an older Host or
 *  backend) counts from the round this window first saw it. */
function leadRequestSighting(
  source: AgentAttentionSource,
  state: AgentDisplayState,
  previous: LeadRequestSighting | undefined,
  nowMs: number | undefined,
  observedAtMs: number | undefined,
): LeadRequestSighting | undefined {
  if (!source.lead || nowMs === undefined) return undefined;
  // Out of sight for a moment, the request keeps the time it was seen at.
  if (state === "unknown") return previous;
  if (!waitsForPerson(state)) return undefined;
  const request = blockedSignature(source);
  if (previous?.request === request) return previous;
  const hostSinceMs = source.tiers.hmux?.attentionSinceUnixMs ?? nowMs;
  return { request, beganAtMs: observedAtMs ?? Math.min(hostSinceMs, nowMs) };
}

/** States in which the watcher sees an agent live, so the next episode it
 *  records happened in front of it. */
const LIVE_EPISODE_STATES: ReadonlySet<AgentDisplayState> = new Set([
  "connecting",
  "working",
  "waiting",
  "blocked",
  "signedOut",
]);

/** u64 10진 문자열 비교 — Number 변환은 2^53 넘는 카운터에서 어긋난다.
 *  host가 u64::to_string으로 만들어 앞자리 0이 없는 canonical 형태다. */
function decimalGreaterThan(left: string, right: string): boolean {
  if (left.length !== right.length) return left.length > right.length;
  return left > right;
}

/** Marks the signature of the Host's own wait for a dialog in the terminal. */
const TERMINAL_DIALOG_SIGNATURE = ":terminal_dialog";

/** blocked 에피소드의 Host-owned dedupe 서명. 프롬프트 해소 시 서명이
 * 리셋되므로 epoch 간 attentionId 재사용은 문제가 되지 않는다. */
function blockedSignature(source: AgentAttentionSource): string {
  const hmux = source.tiers.hmux;
  const dialog = hmux?.inputReason === "terminal_dialog" ? TERMINAL_DIALOG_SIGNATURE : "";
  return `hmux:${hmux?.terminalEpoch ?? "na"}:${hmux?.attention ?? "none"}:${hmux?.attentionId ?? "na"}${dialog}`;
}

/** Host generation + monotonic event discriminator. 같은 replay는 같은 id이고,
 * 새 terminal epoch의 0/1 카운터는 이전 provider 사건과 충돌하지 않는다. */
function stableHostEventId(
  source: AgentAttentionSource,
  kind: "attention" | "turn",
  discriminator: string | undefined,
): string | undefined {
  const epoch = source.tiers.hmux?.terminalEpoch;
  if (!epoch || !discriminator) return undefined;
  return `hmux:${source.seatKey}:${epoch}:${kind}:${discriminator}`;
}

function optionalEventId(eventId: string | undefined): { eventId: string } | object {
  return eventId ? { eventId } : {};
}

function optionalObservedAt(
  observedAtMs: number | undefined,
): { observedAtMs: number } | object {
  return observedAtMs === undefined ? {} : { observedAtMs };
}

function sameRecord<T>(
  left: Readonly<Record<string, T>>,
  right: Readonly<Record<string, T>>,
): boolean {
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every((agentId) => left[agentId] === right[agentId])
  );
}

/** Whether this window observes an Agent's Host session. An Agent with a
 * Host binding that nothing here observes, and no Host state of which ever
 * reached this window, is unobserved: it reads unknown, or the exit the Host
 * reported, never the legacy unobserved default. */
function hostObservation(
  agent: Agent,
  state: HmuxAgentRuntimeState | undefined,
  observers: Parameters<typeof hasSessionAgentRuntimeObservation>[1],
): boolean | undefined {
  const observed = hasSessionAgentRuntimeObservation(state, observers);
  if (observed !== undefined) return observed;
  return agent.runtimeBinding?.runtime === "hmux_managed_v1" &&
    state === undefined
    ? false
    : undefined;
}

function collectSources(): AgentAttentionSource[] {
  const st = useStore.getState();
  const {
    signedOutSwitches,
    recoveryFaultsOver,
    recoveryLimits,
    recoveryUnknown,
    recoveryWaits,
    restingSince,
  } = useAgentAttention.getState();
  const reportsTo = runReportsToOf(st.agents);
  const listed = new Set(st.agents.map((agent) => agent.id));
  // The lead is the agent that is told: the one that started this agent,
  // wherever a person put it since. A dispatched worker's requests are told
  // to nobody, nor are those of a Run whose lead asked not to hear of it.
  const leadOf = (agent: Agent): AgentAttentionSource["lead"] => {
    if (agent.workflowDispatch || agent.leadNotTold) return undefined;
    const agentId = reportsTo(agent);
    return agentId !== undefined && listed.has(agentId)
      ? {
          agentId,
          resting: restingSince[agentId] !== undefined || recoveryUnknown[agentId] === true,
        }
      : undefined;
  };
  return st.agents.map((agent) => {
    const signedOutSwitch = signedOutSwitches[agent.id];
    const continuesAtMs = recoveryWaits[agent.id];
    const limitReached = recoveryLimits[agent.id];
    const faultOver = recoveryFaultsOver[agent.id];
    const heuristic = st.agentActivity[agent.id];
    const lead = leadOf(agent);
    // A chat Agent has no Host: its backend's chat runtime tier stands in for
    // one, and every later rule treats both alike.
    const semantic = structuredAgentTierInputs(
      agent,
      st.structuredAgentRuntimeTiers,
      heuristic,
    ) ?? {
      hmux: st.sessionAgentRuntimeState[agent.sessionId],
      hmuxObserved: hostObservation(
        agent,
        st.sessionAgentRuntimeState[agent.sessionId],
        st.sessionAgentRuntimeObservers[agent.sessionId],
      ),
    };
    return {
      agentId: agent.id,
      sessionId: agent.sessionId,
      // An agent switched from a terminal to chat keeps its old session id.
      seatKey: agentSeatKey(agent) ?? agent.sessionId,
      tiers: {
        heuristic,
        hmuxLiveness: managedLocalRuntimeLiveness(
          agent.runtimeBinding,
          st.hmuxSessionMetadata,
        ),
        ...semantic,
        ...(signedOutSwitch ? { signedOutSwitch } : {}),
        ...(continuesAtMs !== undefined ? { continuesAtMs } : {}),
        ...(limitReached ? { limitReached } : {}),
        ...(faultOver !== undefined ? { faultOver } : {}),
      },
      ...(agent.interactionProfile?.kind !== "structured_protocol" && recoveryUnknown[agent.id]
        ? { recoveryUnknown: true as const }
        : {}),
      ...(lead ? { lead } : {}),
    };
  });
}

function pruneRemovedAgents(agents: readonly Agent[]): void {
  useAgentAttention.getState().prune(
    new Set(agents.map((agent) => agent.sessionId)),
    new Set(agents.map((agent) => agent.id)),
  );
}

/** Asks the backends of these agents again what recovery does for them. */
function readAgain(agentIds: readonly string[]): void {
  const { agents, projects } = useStore.getState();
  const owners = agents
    .filter((agent) => agentIds.includes(agent.id))
    .map((agent) => agentRecoveryBackendProfileId(agent, projects));
  for (const owner of new Set(owners)) if (owner) refreshAgentRecovery(owner);
}

/** 감지자 설치 — 모든 창에서 1회 (dot/unread는 창별 스토어). 반환값으로 해제. */
export function installAgentAttentionWatch(): () => void {
  const previousDisplay = new Map<string, AgentDisplayState>();
  let approvalSignatures: ReadonlyMap<string, string> = new Map();
  let turnCompletedCounts: ReadonlyMap<string, string> = new Map();
  let waitingSince: ReadonlyMap<string, number> = new Map();
  let episodesSeen: ReadonlyMap<string, EpisodeSighting> = new Map();
  let leadRequestsSeen: ReadonlyMap<string, LeadRequestSighting> = new Map();
  let faultsReadAtMs = 0;
  let recheck: ReturnType<typeof setTimeout> | undefined;
  let baseline = true;
  let disposed = false;
  const checkUsageAfterErrors = createErrorUsageCheck();

  const recompute = () => {
    if (disposed) return;
    const sources = collectSources();
    const attention = useAgentAttention.getState();
    const nowMs = Date.now();
    const resolution = deriveAttentionResolution(
      previousDisplay,
      sources,
      attention.armedCompletions,
      {
        baseline,
        approvalSignatures,
        turnCompletedCounts,
        waitingSince,
        episodesSeen,
        leadRequestsSeen,
        turns: attention.turns,
        nowMs,
      },
    );
    baseline = false;
    approvalSignatures = resolution.approvalSignatures;
    turnCompletedCounts = resolution.turnCompletedCounts;
    waitingSince = resolution.waitingSince;
    episodesSeen = resolution.episodesSeen;
    leadRequestsSeen = resolution.leadRequestsSeen;
    clearTimeout(recheck);
    recheck =
      resolution.recheckAtMs === undefined
        ? undefined
        : setTimeout(recompute, Math.max(0, resolution.recheckAtMs - nowMs));
    const knownWaits = Object.fromEntries(resolution.waitingSince);
    const held = new Set(resolution.heldEpisodes);
    for (const source of sources) {
      if (held.has(source.agentId)) continue;
      // A request that is still its lead's reads here as the turn it stands
      // in: the wait for the person begins once the lead had its time.
      previousDisplay.set(
        source.agentId,
        resolution.waitsForLead[source.agentId]
          ? "working"
          : resolution.displayStates[source.agentId],
      );
    }
    for (const agentId of [...previousDisplay.keys()]) {
      if (!(agentId in resolution.displayStates)) previousDisplay.delete(agentId);
    }
    // 변화 없으면 set 자체를 생략 — displayStates 정체성이 구독자 재렌더 신호다.
    const prevStates = attention.displayStates;
    const prevKeys = Object.keys(prevStates);
    const waitsChanged = !sameRecord(attention.waitingSince, knownWaits);
    const waitsForLeadChanged = !sameRecord(
      attention.waitsForLead,
      resolution.waitsForLead,
    );
    const switchingChanged = !sameRecord(
      attention.switchingAccount,
      resolution.switchingAccount,
    );
    const turnsChanged = !sameTurns(attention.turns, resolution.turns);
    const changed =
      waitsChanged ||
      waitsForLeadChanged ||
      switchingChanged ||
      turnsChanged ||
      resolution.bumps.length > 0 ||
      resolution.consumedArms.length > 0 ||
      prevKeys.length !== Object.keys(resolution.displayStates).length ||
      prevKeys.some((id) => prevStates[id] !== resolution.displayStates[id]);
    if (changed) {
      attention.applyAttentionResolution({
        displayStates: resolution.displayStates,
        bumps: resolution.bumps,
        consumedArms: resolution.consumedArms,
        ...(waitsChanged ? { waitingSince: knownWaits } : {}),
        ...(waitsForLeadChanged
          ? { waitsForLead: resolution.waitsForLead }
          : {}),
        ...(switchingChanged
          ? { switchingAccount: resolution.switchingAccount }
          : {}),
        ...(turnsChanged ? { turns: resolution.turns } : {}),
      });
    }
    const { agents, projects, sessionAgentRuntimeState } = useStore.getState();
    checkUsageAfterErrors(agents, projects, sessionAgentRuntimeState);
    if (resolution.faultsHeld.length > 0 && nowMs - faultsReadAtMs >= FAULT_READ_MS) {
      faultsReadAtMs = nowMs;
      readAgain(resolution.faultsHeld);
    }
  };

  const unsubStore = useStore.subscribe((state, previous) => {
    // A removed Agent's attention records go with it, before the recompute
    // reads them.
    if (state.agents !== previous.agents) pruneRemovedAgents(state.agents);
    if (
      state.agents !== previous.agents ||
      state.agentActivity !== previous.agentActivity ||
      state.hmuxSessionMetadata !== previous.hmuxSessionMetadata ||
      state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
      state.sessionAgentRuntimeObservers !== previous.sessionAgentRuntimeObservers ||
      state.structuredAgentRuntimeTiers !== previous.structuredAgentRuntimeTiers
    ) {
      recompute();
    }
  });
  const unsubAttention = useAgentAttention.subscribe((state, previous) => {
    if (
      state.armedCompletions !== previous.armedCompletions ||
      state.signedOutSwitches !== previous.signedOutSwitches ||
      state.recoveryUnknown !== previous.recoveryUnknown ||
      state.restingSince !== previous.restingSince ||
      state.recoveryWaits !== previous.recoveryWaits ||
      state.recoveryLimits !== previous.recoveryLimits ||
      state.recoveryFaultsOver !== previous.recoveryFaultsOver
    ) {
      recompute();
    }
  });
  recompute();
  return () => {
    disposed = true;
    clearTimeout(recheck);
    unsubStore();
    unsubAttention();
  };
}
