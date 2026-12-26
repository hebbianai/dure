import { isAgentUnread, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { readAgentChatTail } from "@/lib/agents/chat/agentChatSessionRuntime";
import { nativeAgentChatRefreshCursor } from "@/lib/agents/chat/nativeAgentChat";
import { observedCloudTurnUnconfirmed, observedTurnCompleted } from "@/lib/agents/chat/observedRuntimeFacts";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { nativeFinalResponse } from "@/lib/agents/nativeFinalResponse";
import { readProviderConversationTranscript } from "@/lib/ipc/conversations";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import { agentKey, type ListAgent, type ListDirect, partyAgentId, type WorkConversationRow } from "@/lib/work/conversationList";
import { finishCandidate } from "@/lib/work/finishedAgents";
import type { WorkListChoices } from "@/lib/work/workSections";
import type { AppState } from "@/store";
import type { Agent } from "@/types";

type Attention = Pick<ReturnType<typeof useAgentAttention.getState>,
	"turns" | "watchedFinishes" | "readMarks" | "restingSince" | "waitsForLead">;
type Runtime = Pick<AppState, "sessionAgentRuntimeState" | "structuredAgentRuntimeTiers">;

interface TurnMessage {
	direct: string;
	seq: number;
	atMs: number;
}

interface TurnRead {
	message?: TurnMessage;
	agentId: string;
	kind: "chat" | "terminal";
	session: string;
	version: string;
	read(): Promise<boolean | undefined>;
}

/** The activity feed replaces even unchanged records on reconnect. Compare
 * the fields that identify a turn after ruling out work and attention. */
function turnRead(agent: Agent, runtime: Runtime, resting: boolean, ended: boolean): TurnRead | false {
	const profile = agent.interactionProfile;
	if (profile) {
		const session = profile.interactionSessionId;
		const activity = runtime.structuredAgentRuntimeTiers[profile.backendProfileId]?.[agent.id];
		if (activity && (activity.interactionSessionId !== session || activity.activity === "working" ||
			activity.lifecycle === "starting")) return false;
		if (!ended && (activity?.attention !== "none" || activity.wait)) return false;
		return {
			agentId: agent.id,
			kind: "chat",
			session,
			version: JSON.stringify([session, activity?.timelineEpoch, activity?.turnCompletedSequence,
				activity?.lifecycle, ended]),
			async read() {
				const page = await readAgentChatTail(profile);
				if (!page || page.binding.agentId !== agent.id || page.binding.interactionSessionId !== session ||
					(activity && page.binding.timelineEpoch !== activity.timelineEpoch)) return undefined;
				return ended ? !observedCloudTurnUnconfirmed(page) : observedTurnCompleted(page);
			},
		};
	}
	const host = runtime.sessionAgentRuntimeState[agent.sessionId];
	if (host && (host.activity === "working" || host.attention !== "none" || host.heldPrompts)) return false;
	const record = nativeConversationRecord(agent, host, resting ? "exited" : "waiting");
	if (!record) return false;
	const { source, terminalEpoch } = record;
	return {
		agentId: agent.id,
		kind: "terminal",
		session: JSON.stringify([agent.sessionId, source.provider, source.conversationId]),
		version: nativeAgentChatRefreshCursor({
			conversationId: source.conversationId, terminalEpoch,
			turnCompletedCount: host?.turnCompletedCount, working: false,
		}),
		async read() {
			const transcript = await readProviderConversationTranscript(source.provider, source.conversationId);
			return transcript.historyComplete && nativeFinalResponse(source, transcript) !== null;
		},
	};
}

type WorkTurnReads = Map<string, TurnRead | false>;

/** Work's own read marks protect direct conversations. Only a row without
 * one relies on a result acknowledged in Spaces. A veto also invalidates
 * an earlier success if a turn starts and is canceled without a new count. */
export function workTurnReads(
	rows: readonly WorkConversationRow<ListAgent & { app: Agent }>[],
	choices: WorkListChoices,
	states: Readonly<Record<string, AgentDisplayState | undefined>>,
	nowMs: number,
	runtime: Runtime,
	attention: Attention,
): WorkTurnReads {
	const reads: WorkTurnReads = new Map();
	for (const row of rows) {
		if (!row.agent) continue;
		const candidate = finishCandidate(row, choices, states, nowMs);
		const { app, id } = row.agent;
		if (!candidate || attention.waitsForLead[id] || (!row.direct && isAgentUnread(attention, id))) {
			reads.set(row.key, false);
		} else if (candidate === "quiet" || app.interactionProfile) {
			const request = turnRead(app, runtime, attention.restingSince[id] !== undefined, candidate === "ended");
			// An ended Chat may be removable after a failed turn. Only the
			// quiet path establishes normal completion for a direct message.
			if (request && candidate === "quiet" && row.direct && row.atMs !== undefined) {
				request.message = { direct: row.direct.key, seq: row.direct.newest.seq, atMs: row.atMs };
			}
			reads.set(row.key, request);
		}
	}
	return reads;
}

interface Verdict {
	message?: TurnMessage;
	agentId: string;
	session: string;
	version: string;
	finished: boolean;
	retryAt?: number;
}

type Verdicts = ReadonlyMap<string, Verdict>;
type Job = [string, TurnRead];

// One entry per backend-qualified row key. Retain no agents, transcripts
// or read callbacks when the sidebar closes.
const MAX_VERDICTS = 1024;
let verdicts: Verdicts = new Map();
export const workTurnVerdicts = () => verdicts;
// The Hub observes Work without keeping a list open or scheduling reads.
// Publish newly confirmed rows together after the queue drains. Withdrawals
// outside the queue (including work while the list is closed) go out at once.
const listeners = new Set<() => void>();
let settledSnapshot = verdicts;
export const settledWorkVerdicts = () => settledSnapshot;
export function subscribeSettledWork(notify: () => void) {
	listeners.add(notify);
	return () => { listeners.delete(notify); };
}

function publishSettled() {
	settledSnapshot = verdicts;
	for (const notify of listeners) notify();
}

/** Match a confirmed Work result to the current message and runtime, even
 * with Work closed. Constructing a turn identity never runs its read. */
export function settledWorkTimes(
	snapshot: Verdicts,
	agents: readonly Agent[],
	directs: readonly ListDirect[],
	runtime: Runtime,
	resting: Attention["restingSince"],
) {
	const times = new Map<Agent, number>();
	if (!snapshot.size) return times;
	const byKey = new Map(agents.map((agent) => [workRowKeyOf(agent), agent]));
	for (const row of directs) {
		const id = partyAgentId(row);
		if (!id) continue;
		const key = agentKey(row.source.profile, id);
		const agent = byKey.get(key);
		if (!agent) continue;
		// As in workConversationList, only the first (newest) direct gets the agent.
		byKey.delete(key);
		const verdict = snapshot.get(key);
		if (!verdict?.finished || !verdict.message) continue;
		const { direct, seq, atMs } = verdict.message;
		if (row.key !== direct || row.newest.seq !== seq || row.newest.atMs !== atMs || row.asking || row.notSent) continue;
		const current = turnRead(agent, runtime, resting[agent.id] !== undefined, false);
		if (current && matches(verdict, current)) times.set(agent, atMs);
	}
	return times;
}

const lists = new Map<() => void, WorkTurnReads>();
const active = new Map<string, TurnRead>();
let chats: Job[] = [];
let terminals: Job[] = [];
let running = false;

function publish(next: Map<string, Verdict>, batch = false) {
	while (next.size > MAX_VERDICTS) next.delete(next.keys().next().value!);
	verdicts = next;
	if (!batch) publishSettled();
	for (const notify of lists.keys()) notify();
}

/** The newest native transcript can read up to 64 MiB. Run those reads
 * serially, behind the smaller Chat tails. Never start a second batch
 * when a list changes or remounts during a read. */
async function drain() {
	running = true;
	while (chats.length || terminals.length) {
		const batch = chats.length ? chats.splice(0, 8) : terminals.splice(0, 1);
		const results = await Promise.all(batch.map(async ([key, request]) => {
			active.set(key, request);
			const finished = await request.read().catch(() => undefined);
			return { key, request, finished };
		}));
		const next = new Map(verdicts);
		for (const { key, request, finished } of results) {
			if (active.get(key) !== request) continue;
			active.delete(key);
			next.delete(key);
			next.set(key, {
				message: request.message,
				agentId: request.agentId, session: request.session, version: request.version, finished: finished === true,
				...(finished === undefined && { retryAt: Date.now() + 60_000 }),
			});
		}
		publish(next, true);
	}
	running = false;
	publishSettled();
}

function matches(previous: Verdict | TurnRead, request: TurnRead) {
	return previous.session === request.session && previous.version === request.version;
}

function schedule() {
	chats = [];
	terminals = [];
	const wanted: WorkTurnReads = new Map();
	for (const reads of lists.values()) {
		for (const [key, request] of reads) wanted.set(key, request);
	}
	let next: Map<string, Verdict> | undefined;
	const now = Date.now();
	for (const [key, request] of wanted) {
		const pending = active.get(key);
		if (pending && request && matches(pending, request)) continue;
		active.delete(key);
		const previous = verdicts.get(key);
		if (!request) {
			if (previous && previous.retryAt === undefined) {
				next ??= new Map(verdicts);
				next.delete(key);
			}
			continue;
		}
		if (previous && (previous.retryAt !== undefined ? previous.retryAt > now : matches(previous, request))) continue;
		(request.kind === "chat" ? chats : terminals).push([key, request]);
	}
	if (next) publish(next);
	if (!running && (chats.length || terminals.length)) void drain();
}

/** Only completed turns are counted, so a turn that was cut off leaves the
 * version as it was. Seeing the agent at work drops its result, also while no
 * list is open. */
useAgentAttention.subscribe(({ displayStates }, previous) => {
	if (displayStates === previous.displayStates || (!verdicts.size && !active.size)) return;
	const rests = ({ agentId }: { agentId: string }) => {
		const state = displayStates[agentId];
		return !state || state === "waiting" || state === "exited";
	};
	for (const [key, request] of active) if (!rests(request)) active.delete(key);
	const next = new Map([...verdicts].filter(([, verdict]) => verdict.retryAt !== undefined || rests(verdict)));
	if (next.size < verdicts.size) publish(next);
});

/** What the Chat itself answered right before a removal wins over the result
 * the list showed. */
export function forgetTurn(key: string) {
	const next = new Map(verdicts);
	if (next.delete(key)) publish(next);
}

/** A list change is the only retry trigger. An idle list never polls. */
export function watchWorkTurns(reads: WorkTurnReads, notify: () => void) {
	lists.set(notify, reads);
	schedule();
	return () => {
		lists.delete(notify);
		schedule();
	};
}

/** The list keeps its previous result while a quiet session is rechecked.
 * Removal needs the exact version both at confirmation and immediately
 * before removal, so it never acts on a provisional result. */
export function confirmedTurns(reads: WorkTurnReads, snapshot: Verdicts, confirmed?: Verdicts) {
	const turns = new Map<string, boolean>();
	for (const [key, request] of reads) {
		const previous = snapshot.get(key);
		const original = confirmed?.get(key);
		turns.set(key, !!request && !!previous?.finished && previous.session === request.session &&
			(!confirmed || (matches(previous, request) && !!original?.finished && matches(original, request))));
	}
	return turns;
}
