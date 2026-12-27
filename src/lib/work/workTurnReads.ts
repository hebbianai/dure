import { shallow } from "zustand/shallow";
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
import { finishCandidate, quietSince, unreadableTurnEndsAt } from "@/lib/work/finishedAgents";
import type { WorkListChoices } from "@/lib/work/workSections";
import type { AppState } from "@/store";
import type { Agent } from "@/types";

type Attention = Pick<ReturnType<typeof useAgentAttention.getState>,
	"turns" | "watchedFinishes" | "readMarks" | "restingSince" | "waitsForLead">;
type Runtime = Pick<AppState, "sessionAgentRuntimeState" | "structuredAgentRuntimeTiers">;

/** Since when the row was quiet (`quietSince`), and the message that says so
 * where the agent has a conversation with the person. */
interface QuietPoint {
	direct?: string;
	seq?: number;
	atMs: number;
}

interface TurnIdentity {
	quiet?: QuietPoint;
	agentId: string;
	session: string;
	completed?: string;
	version: string;
}

interface TurnRead extends TurnIdentity {
	kind: "chat" | "terminal";
	/** It rests for so long that a turn nobody can read any more, or that was
	 * stopped, counts as ended (`unreadableTurnEndsAt`). */
	longAtRest: boolean;
	/** "stopped": the Chat's last turn was canceled, less than
	 * `longAtRest` ago. */
	read(): Promise<boolean | "stopped" | undefined>;
}

/** The activity feed replaces even unchanged records on reconnect. Compare
 * the fields that identify a turn after ruling out work and attention. */
function turnRead(agent: Agent, runtime: Runtime, attention: Pick<Attention, "restingSince" | "turns">, ended: boolean, longAtRest = false): TurnRead | false {
	const resting = attention.restingSince[agent.id] !== undefined;
	const profile = agent.interactionProfile;
	if (profile) {
		const session = profile.interactionSessionId;
		const activity = runtime.structuredAgentRuntimeTiers[profile.backendProfileId]?.[agent.id];
		if (activity && (activity.interactionSessionId !== session || activity.activity === "working" ||
			activity.lifecycle === "starting")) return false;
		// Its backend may report nothing more of an agent at rest.
		if (!ended && (activity ? activity.attention !== "none" || activity.wait : !resting)) return false;
		return {
			agentId: agent.id,
			kind: "chat",
			longAtRest,
			session,
			completed: activity?.turnCompletedSequence,
			version: JSON.stringify([session, activity?.timelineEpoch, activity?.turnCompletedSequence,
				activity?.lifecycle, ended, longAtRest]),
			async read() {
				const page = await readAgentChatTail(profile);
				if (!page || page.binding.agentId !== agent.id || page.binding.interactionSessionId !== session ||
					(activity && page.binding.timelineEpoch !== activity.timelineEpoch)) return undefined;
				if (ended) return !observedCloudTurnUnconfirmed(page);
				const completed = observedTurnCompleted(page);
				return completed === "stopped" ? longAtRest || "stopped" : completed;
			},
		};
	}
	const host = runtime.sessionAgentRuntimeState[agent.sessionId];
	if (host && (host.activity === "working" || host.attention !== "none" || host.heldPrompts)) return false;
	const record = nativeConversationRecord(agent, host, resting ? "exited" : "waiting");
	// The attention watch keeps the last count when the Host goes away at rest.
	const completed = host?.turnCompletedCount ?? attention.turns[agent.id]?.completed.toString();
	if (!record) {
		// Nothing on this computer names its conversation, as for a server's agent.
		return resting && {
			agentId: agent.id, kind: "terminal", longAtRest, completed, session: agent.sessionId,
			version: JSON.stringify([completed, longAtRest]),
			read: async () => longAtRest,
		};
	}
	const { source, terminalEpoch } = record;
	return {
		agentId: agent.id,
		kind: "terminal",
		longAtRest,
		completed,
		session: JSON.stringify([agent.sessionId, source.provider, source.conversationId]),
		version: JSON.stringify([nativeAgentChatRefreshCursor({
			conversationId: source.conversationId, terminalEpoch,
			turnCompletedCount: host?.turnCompletedCount, working: false,
		}), longAtRest]),
		async read() {
			const transcript = await readProviderConversationTranscript(source.provider, source.conversationId);
			if (!transcript.historyComplete) return longAtRest;
			// A missing answer can be a stop or a failure: the row stays.
			return nativeFinalResponse(source, transcript) !== null;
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
			const request = turnRead(app, runtime, attention, candidate === "ended", nowMs >= unreadableTurnEndsAt(row.agent));
			// An ended Chat may be removable after a failed turn. Only the
			// quiet path says since when an agent that is done was quiet.
			const atMs = quietSince(row);
			if (request && candidate === "quiet" && atMs !== undefined) {
				request.quiet = { atMs, ...(row.direct && { direct: row.direct.key, seq: row.direct.newest.seq }) };
			}
			reads.set(row.key, request);
		}
	}
	return reads;
}

interface Verdict extends TurnIdentity {
	finished: boolean;
	/** Its last turn was stopped before it was done: the row stays and says so. */
	stopped: boolean;
	retryAt?: number;
}

/** A failed read that proved nothing: kept only so that it isn't repeated at once. */
const waitsToRead = ({ finished, retryAt }: Verdict) => !finished && retryAt !== undefined;

type Verdicts = ReadonlyMap<string, Verdict>;
type Job = [string, TurnRead];

// One entry per backend-qualified row key. Retain no agents, transcripts
// or read callbacks when the sidebar closes.
const MAX_VERDICTS = 1024;
let verdicts: Verdicts = new Map();
export const workTurnVerdicts = () => verdicts;
// The Hub observes Work without keeping a list open or scheduling reads.
// Coalesce results until the queue drains or five seconds pass. Withdrawals
// outside the queue (including work while the list is closed) go out at once.
const listeners = new Set<() => void>();
let settledSnapshot = verdicts;
export const settledWorkVerdicts = () => settledSnapshot;
export const turnWasStopped = (key: string) => settledSnapshot.get(key)?.stopped === true;
export function subscribeSettledWork(notify: () => void) {
	listeners.add(notify);
	return () => { listeners.delete(notify); };
}

function publishSettled() {
	if (settledSnapshot === verdicts) return;
	settledSnapshot = verdicts;
	for (const notify of listeners) notify();
}

/** Match a confirmed Work result to the current message and runtime, even
 * with Work closed. The phone compares the time of an agent without a
 * conversation to the rest and activity it lists itself. Constructing a turn identity never runs its read. */
function settledWorkTimes(
	snapshot: Verdicts,
	agents: readonly Agent[],
	directs: readonly ListDirect[],
	runtime: Runtime,
	attention: Pick<Attention, "restingSince" | "turns">,
) {
	const finished = new Map<Agent, number>();
	const stopped = new Map<Agent, number>();
	const byKey = new Map(agents.map((agent) => [workRowKeyOf(agent), agent]));
	const confirm = (key: string, agent: Agent, direct?: ListDirect) => {
		const verdict = snapshot.get(key);
		if (!verdict?.quiet || !(verdict.finished || verdict.stopped)) return;
		const { quiet } = verdict;
		if (quiet.direct !== direct?.key || quiet.seq !== direct?.newest.seq || (direct && quiet.atMs !== direct.newest.atMs)) return;
		const current = turnRead(agent, runtime, attention, false);
		if (!current || current.session !== verdict.session) return;
		// Rest stops a provider without a new turn. Outside rest a changed
		// lifecycle can mean lost cloud contact, so require the exact version.
		const resting = attention.restingSince[agent.id] !== undefined;
		if (resting ? current.completed === verdict.completed : matches(verdict, current))
			(verdict.finished ? finished : stopped).set(agent, quiet.atMs);
	};
	for (const row of directs) {
		const id = partyAgentId(row);
		if (!id) continue;
		const key = agentKey(row.source.profile, id);
		const agent = byKey.get(key);
		if (!agent) continue;
		// As in workConversationList, only the first (newest) direct gets the agent.
		byKey.delete(key);
		if (!row.asking && !row.notSent) confirm(key, agent, row);
	}
	for (const [key, agent] of byKey) confirm(key, agent);
	return { finished, stopped };
}

/** Keep the layout's input stable across equivalent feed snapshots. This
 * cache belongs to the mounted layout, so it never retains agents globally. */
export function createSettledWorkTimes() {
	let previous = { finished: new Map<Agent, number>(), stopped: new Map<Agent, number>() };
	return (...args: Parameters<typeof settledWorkTimes>) => {
		if (!args[0].size && !previous.finished.size && !previous.stopped.size) return previous;
		const next = settledWorkTimes(...args);
		if (!shallow(previous.finished, next.finished) || !shallow(previous.stopped, next.stopped)) previous = next;
		return previous;
	};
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
	const ready: { key: string; request: TurnRead; finished: boolean; stopped: boolean; unread: boolean }[] = [];
	let timer: ReturnType<typeof setTimeout> | undefined;
	// A slow member of a Chat batch must not hold back its ready siblings.
	function flush() {
		if (!ready.length) return;
		const next = new Map(verdicts);
		for (const { key, request, finished, stopped, unread } of ready.splice(0)) {
			if (active.get(key) !== request) continue;
			active.delete(key);
			next.delete(key);
			next.set(key, {
				quiet: request.quiet, completed: request.completed,
				agentId: request.agentId, session: request.session, version: request.version, finished, stopped,
				...(unread && { retryAt: Date.now() + 60_000 }),
			});
		}
		publish(next, true);
	}
	while (chats.length || terminals.length) {
		const batch = chats.length ? chats.splice(0, 8) : terminals.splice(0, 1);
		await Promise.all(batch.map(async ([key, request]) => {
			active.set(key, request);
			const answer = await request.read().catch(() => undefined);
			ready.push({ key, request, finished: answer === undefined ? request.longAtRest : answer === true, stopped: answer === "stopped", unread: answer === undefined });
			timer ??= setTimeout(() => {
				timer = undefined;
				flush();
				publishSettled();
			}, 5_000);
		}));
		flush();
	}
	clearTimeout(timer);
	running = false;
	publishSettled();
}

function matches(previous: TurnIdentity, request: TurnRead) {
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
		if (pending && request && matches(pending, request)) {
			pending.quiet = request.quiet;
			continue;
		}
		active.delete(key);
		const previous = verdicts.get(key);
		if (!request) {
			if (previous && !waitsToRead(previous)) {
				next ??= new Map(verdicts);
				next.delete(key);
			}
			continue;
		}
		if (previous?.retryAt !== undefined) {
			if (previous.retryAt > now) continue;
		} else if (previous && matches(previous, request)) {
			// A correction or deletion changes the direct message without
			// changing the provider's turn. Reuse its verdict without a read.
			const { quiet } = request;
			if (quiet?.direct !== previous.quiet?.direct || quiet?.seq !== previous.quiet?.seq ||
				quiet?.atMs !== previous.quiet?.atMs) {
				next ??= new Map(verdicts);
				next.set(key, { ...previous, quiet });
			}
			continue;
		}
		(request.kind === "chat" ? chats : terminals).push([key, request]);
	}
	if (next) publish(next);
	if (!running && (chats.length || terminals.length)) void drain();
}

/** Only completed turns are counted, so a turn that was cut off leaves the
 * version as it was. Seeing the agent at work drops its result, also while no
 * list is open. */
useAgentAttention.subscribe(({ displayStates, restingSince, restingAfterFailure }, previous) => {
	if (!verdicts.size && !active.size) return;
	if (displayStates === previous.displayStates && restingSince === previous.restingSince &&
		restingAfterFailure === previous.restingAfterFailure) return;
	const rests = ({ agentId }: { agentId: string }) => {
		if (restingAfterFailure[agentId]) return false;
		const state = displayStates[agentId];
		return !state || state === "waiting" || state === "exited" || (state === "unknown" && restingSince[agentId] !== undefined);
	};
	for (const [key, request] of active) if (!rests(request)) active.delete(key);
	const next = new Map([...verdicts].filter(([, verdict]) => waitsToRead(verdict) || rests(verdict)));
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
