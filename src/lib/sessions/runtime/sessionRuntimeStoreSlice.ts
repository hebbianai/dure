// Session-runtime store slice — the runtime-only (never persisted) projection
// of live session facts: activity, Host-owned agent runtime state, Hmux attach
// metadata, cwd/title/provider detection, and restart/refresh signals.
// Extracted from store.ts as a composition slice (precedent:
// providerLaunchDefaultsStoreSlice); implementations moved verbatim so update
// and no-op semantics are unchanged.

import type { ProviderMoveNotice, ScheduleNotice } from "@/lib/ipc/dureAgentRuntimeTypes";
import { pageWork } from "@/lib/workspace/performance/pageWork";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import {
	type AgentRuntimeNotice,
	sameAgentRuntimeRepair,
} from "@/lib/agents/agentRuntimeRepair";
import {
	applyStructuredAgentRuntimeUpdate,
	type StructuredAgentRuntimeTiers,
	type StructuredAgentRuntimeUpdate,
} from "@/lib/agents/structuredAgentRuntime";
import { promptLine } from "@/lib/agents/promptLine";
import { compareDecimalStrings } from "@/lib/decimalString";
import { hostTurnMoved } from "@/lib/sessions/runtime/hostTurnActivity";
import { mergeHmuxSessionMetadata } from "@/lib/hmux/identity/hmuxSessionMetadata";
import type { HmuxAgentRuntimeState, HmuxSessionSummary } from "@/lib/ipc";
import { omitRecordKeys } from "@/lib/persistence/storeCollections";
import { sanitizeSessionTitle } from "@/lib/sessions/sessionTitle";
import type { AgentActivity, Provider } from "@/types";

export interface SessionAgentRuntimeObservation {
	publish(state: HmuxAgentRuntimeState): void;
	dispose(): void;
}

/** Observer identities retain only the Host epoch they currently observe. */
type SessionAgentRuntimeObservers = Record<string, string | null>;

export function hasSessionAgentRuntimeObservation(
	state: HmuxAgentRuntimeState | undefined,
	observers: SessionAgentRuntimeObservers | undefined,
): boolean | undefined {
	if (observers === undefined) return undefined;
	return (
		state !== undefined &&
		Object.values(observers).includes(state.terminalEpoch)
	);
}

type AgentScheduleNotice = (ScheduleNotice | ProviderMoveNotice) &
	Pick<AgentRuntimeLaunchPresentation, "ownerKey" | "selectionRevision" | "routeAuthority">;

export interface SessionRuntimeStoreSlice {
	// runtime (not persisted)
	agentActivity: Record<string, AgentActivity>;
	/** Host-owned semantic state for Hmux agent sessions; runtime-only and revision fenced. */
	sessionAgentRuntimeState: Record<string, HmuxAgentRuntimeState>;
	/** Local stream lifetimes; an empty entry means the retained facts are unobserved. */
	sessionAgentRuntimeObservers: Record<string, SessionAgentRuntimeObservers>;
	/** The chat runtime's Host-like tier, by backend profile, present only
	 * while that backend's activity subscription is live. */
	structuredAgentRuntimeTiers: StructuredAgentRuntimeTiers;
	/** Missed handoffs, else the move to another provider, by terminal session
	 * and backend profile. */
	sessionScheduleNotices: Record<string, Record<string, AgentScheduleNotice>>;
	/** Complete backend-committed launch selection keyed by registered Agent. */
	agentRuntimeLaunchPresentation: Record<
		string,
		AgentRuntimeLaunchPresentation
	>;
	/** The held wake or change parked for repair, by registered Agent: present
	 * from the inspection that showed it until one shows the Agent's runtime
	 * otherwise or a committed runtime replaces it. */
	agentRuntimeRepair: Record<string, AgentRuntimeNotice>;
	/** Exact attach receipts keyed by [workspaceId, sessionId]; runtime-only. */
	hmuxSessionMetadata: Record<string, HmuxSessionSummary>;
	/** Monotonic manual refresh requests keyed by DockView pane id; runtime-only. */
	terminalRefreshRequests: Record<string, number>;
	/** 세션별 라이브 cwd (터미널 OSC 7로 갱신) — herdr식 쉘→프로젝트 자동 인식 */
	sessionCwd: Record<string, string>;
	/** The provider the Host last named in each session, null when it found no
	 *  agent: by process inspection, and for a managed agent also by the
	 *  conversation it launched, which a new Host knows before its first
	 *  inspection. Read it through runningProvider. */
	sessionAgent: Record<string, Provider | null>;
	/** 세션의 터미널 타이틀 (OSC 0/2) — herdr식으로 감지된 세션 이름에 사용 */
	sessionTitle: Record<string, string>;
	/** herdr식 활동 — 에이전트 훅(UserPromptSubmit)이 보고하는 "지금 하는 작업"
	 *  (최근 프롬프트). 세션 id로 매핑, 휘발(persist 제외). */
	sessionActivity: Record<string, { text: string; at?: number }>;

	setAgentActivity: (agentId: string, a: AgentActivity) => void;
	/** Records what an inspection showed parked for the Agent; `undefined`
	 * when it showed nothing parked. */
	setAgentRuntimeRepair: (
		agentId: string,
		repair: AgentRuntimeNotice | undefined,
	) => void;
	beginSessionAgentRuntimeObservation: (
		sessionId: string,
	) => SessionAgentRuntimeObservation;
	setSessionAgentRuntimeState: (
		sessionId: string,
		state: HmuxAgentRuntimeState,
	) => void;
	/** Apply one activity subscription event to a backend's tier; `null`
	 * withdraws the tier when its subscription ends. */
	applyStructuredAgentRuntime: (
		backendProfileId: string,
		update: StructuredAgentRuntimeUpdate | null,
	) => void;
	setHmuxSessionMetadata: (session: HmuxSessionSummary) => void;
	setHmuxSessionsMetadata: (sessions: readonly HmuxSessionSummary[]) => void;
	requestTerminalRefresh: (paneId: string) => void;
	setSessionCwd: (sessionId: string, cwd: string) => void;
	setSessionAgent: (sessionId: string, kind: Provider | null) => void;
	setSessionTitle: (sessionId: string, title: string) => void;
	/** Latest prompt and activity time from a native hook or structured timeline.
	 * A time that moved less than `timeStepMs` past the one last told is no news
	 * by itself: every agent row, their order and the phone's list derive from
	 * it. A new prompt always is. */
	setSessionActivity: (
		sessionId: string,
		text: string,
		observedAt?: number,
		timeStepMs?: number,
	) => void;
	forgetSessionRuntime: (sessionIds: readonly string[]) => void;
}

type SliceSet = (
	updater: (
		state: SessionRuntimeStoreSlice,
	) => SessionRuntimeStoreSlice | Partial<SessionRuntimeStoreSlice>,
) => void;

function projectAgentRuntimeState(
	current: SessionRuntimeStoreSlice,
	sessionId: string,
	state: HmuxAgentRuntimeState,
): Record<string, HmuxAgentRuntimeState> {
	const previous = current.sessionAgentRuntimeState[sessionId];
	if (
		previous?.terminalEpoch === state.terminalEpoch &&
		compareDecimalStrings(state.revision, previous.revision) <= 0
	) {
		return current.sessionAgentRuntimeState;
	}
	return { ...current.sessionAgentRuntimeState, [sessionId]: state };
}

/** The runtime state, and the session's activity time when the Host shows a
 * turn starting or ending (`hostTurnMoved`); the prompt text stays as the
 * Chat or conversation gave it. */
function projectRuntime(
	current: SessionRuntimeStoreSlice,
	sessionId: string,
	state: HmuxAgentRuntimeState,
	now = Date.now(),
): Pick<SessionRuntimeStoreSlice, "sessionAgentRuntimeState"> &
	Partial<Pick<SessionRuntimeStoreSlice, "sessionActivity">> {
	pageWork.counts["event.hostObservation"]++;
	const sessionAgentRuntimeState = projectAgentRuntimeState(current, sessionId, state);
	const previous = current.sessionActivity[sessionId];
	if (
		sessionAgentRuntimeState === current.sessionAgentRuntimeState ||
		!hostTurnMoved(current.sessionAgentRuntimeState[sessionId], state) ||
		(previous?.at !== undefined && now <= previous.at)
	) {
		return { sessionAgentRuntimeState };
	}
	return {
		sessionAgentRuntimeState,
		sessionActivity: {
			...current.sessionActivity,
			[sessionId]: { text: previous?.text ?? "", at: now },
		},
	};
}

export function createSessionRuntimeStoreSlice(
	set: SliceSet,
): SessionRuntimeStoreSlice {
	const setHmuxSessionsMetadata = (sessions: readonly HmuxSessionSummary[]) =>
		set((current) => {
			const hmuxSessionMetadata = mergeHmuxSessionMetadata(
				current.hmuxSessionMetadata,
				sessions,
			);
			return hmuxSessionMetadata === current.hmuxSessionMetadata
				? current
				: { hmuxSessionMetadata };
		});

	return {
		agentActivity: {},
		sessionAgentRuntimeState: {},
		sessionAgentRuntimeObservers: {},
		structuredAgentRuntimeTiers: {},
		agentRuntimeLaunchPresentation: {},
		sessionScheduleNotices: {},
		agentRuntimeRepair: {},
		hmuxSessionMetadata: {},
		terminalRefreshRequests: {},
		sessionCwd: {},
		sessionAgent: {},
		sessionTitle: {},
		sessionActivity: {},

		setAgentActivity: (agentId, a) =>
			set((s) =>
				s.agentActivity[agentId] === a
					? s
					: { agentActivity: { ...s.agentActivity, [agentId]: a } },
			),
		setAgentRuntimeRepair: (agentId, repair) =>
			set((s) => {
				if (sameAgentRuntimeRepair(s.agentRuntimeRepair[agentId], repair))
					return s;
				return {
					agentRuntimeRepair: repair
						? { ...s.agentRuntimeRepair, [agentId]: repair }
						: omitRecordKeys(s.agentRuntimeRepair, new Set([agentId])),
				};
			}),
		beginSessionAgentRuntimeObservation: (sessionId) => {
			const id = crypto.randomUUID();
			set((current) => ({
				sessionAgentRuntimeObservers: {
					...current.sessionAgentRuntimeObservers,
					[sessionId]: {
						...current.sessionAgentRuntimeObservers[sessionId],
						[id]: null,
					},
				},
			}));
			return {
				publish: (state) =>
					set((current) => {
						const observers = current.sessionAgentRuntimeObservers[sessionId];
						// Disposal or session removal revokes this exact writer permanently.
						if (!observers || !(id in observers)) return current;
						const epoch = observers[id];
						if (
							epoch !== null &&
							(epoch !== state.terminalEpoch ||
								epoch !== current.sessionAgentRuntimeState[sessionId]?.terminalEpoch)
						) {
							return current;
						}
						const projected = projectRuntime(current, sessionId, state);
						if (observers[id] === state.terminalEpoch) {
							return projected.sessionAgentRuntimeState ===
								current.sessionAgentRuntimeState
								? current
								: projected;
						}
						// Publish the snapshot and its availability atomically, including equal-revision reconnects.
						return {
							...projected,
							sessionAgentRuntimeObservers: {
								...current.sessionAgentRuntimeObservers,
								[sessionId]: { ...observers, [id]: state.terminalEpoch },
							},
						};
					}),
				dispose: () =>
					set((current) => {
						const observers = current.sessionAgentRuntimeObservers[sessionId];
						if (!observers || !(id in observers)) return current;
						const remaining = { ...observers };
						delete remaining[id];
						return {
							sessionAgentRuntimeObservers: {
								...current.sessionAgentRuntimeObservers,
								[sessionId]: remaining,
							},
						};
					}),
			};
		},
		setSessionAgentRuntimeState: (sessionId, state) =>
			set((current) => {
				const projected = projectRuntime(current, sessionId, state);
				return projected.sessionAgentRuntimeState === current.sessionAgentRuntimeState
					? current
					: projected;
			}),
		applyStructuredAgentRuntime: (backendProfileId, update) =>
			set((current) => {
				const tiers = current.structuredAgentRuntimeTiers;
				if (update === null) {
					if (!(backendProfileId in tiers)) return current;
					const next = { ...tiers };
					delete next[backendProfileId];
					return { structuredAgentRuntimeTiers: next };
				}
				return {
					structuredAgentRuntimeTiers: {
						...tiers,
						[backendProfileId]: applyStructuredAgentRuntimeUpdate(
							tiers[backendProfileId],
							update,
						),
					},
				};
			}),
		setHmuxSessionMetadata: (session) => setHmuxSessionsMetadata([session]),
		setHmuxSessionsMetadata,
		requestTerminalRefresh: (paneId) =>
			set((current) => ({
				terminalRefreshRequests: {
					...current.terminalRefreshRequests,
					[paneId]: (current.terminalRefreshRequests[paneId] ?? 0) + 1,
				},
			})),
		setSessionCwd: (sessionId, cwd) =>
			set((st) => {
				// Normalize at the write boundary so project grouping's prefix
				// matching never sees a trailing-slash variant of the same path.
				const clean = cwd.length > 1 ? cwd.replace(/\/+$/, "") : cwd;
				return st.sessionCwd[sessionId] === clean
					? st
					: { sessionCwd: { ...st.sessionCwd, [sessionId]: clean } };
			}),
		setSessionAgent: (sessionId, kind) =>
			set((st) =>
				st.sessionAgent[sessionId] === kind
					? st
					: { sessionAgent: { ...st.sessionAgent, [sessionId]: kind } },
			),
		setSessionTitle: (sessionId, title) =>
			set((st) => {
				const clean = sanitizeSessionTitle(title);
				return st.sessionTitle[sessionId] === clean
					? st
					: { sessionTitle: { ...st.sessionTitle, [sessionId]: clean } };
			}),
		setSessionActivity: (sessionId, text, observedAt, timeStepMs = 0) =>
			set((st) => {
				const line = promptLine(text);
				const previous = st.sessionActivity[sessionId];
				const samePrompt = !line || previous?.text === line;
				if (observedAt === undefined) {
					if (samePrompt) return st;
				} else if (
					!Number.isFinite(observedAt) ||
					observedAt < 0 ||
					(previous?.at !== undefined &&
						(observedAt <= previous.at ||
							(samePrompt && observedAt < previous.at + timeStepMs)))
				) {
					return st;
				}
				// Replay uses provider time, never the time the UI reattached.
				// A bounded tail may omit the prompt while still proving new activity.
				return {
					sessionActivity: {
						...st.sessionActivity,
						[sessionId]: {
							text: line || previous?.text || "",
							at: observedAt ?? previous?.at,
						},
					},
				};
			}),
		forgetSessionRuntime: (sessionIds) =>
			set((st) => {
				const ids = new Set(sessionIds);
				if (ids.size === 0) return st;
				const withoutSessions = <T>(record: Record<string, T>) =>
					Object.fromEntries(
						Object.entries(record).filter(([id]) => !ids.has(id)),
					);
				return {
					sessionAgentRuntimeObservers: withoutSessions(
						st.sessionAgentRuntimeObservers,
					),
					sessionAgentRuntimeState: withoutSessions(
						st.sessionAgentRuntimeState,
					),
					sessionCwd: withoutSessions(st.sessionCwd),
					sessionAgent: withoutSessions(st.sessionAgent),
					sessionTitle: withoutSessions(st.sessionTitle),
					sessionActivity: withoutSessions(st.sessionActivity),
				};
			}),
	};
}
