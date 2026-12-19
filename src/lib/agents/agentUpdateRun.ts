import {
	type AgentUpdateCandidate,
	type AgentUpdateRowState,
	holdsRun,
	isPending,
	updateOrder,
} from "@/lib/agents/agentUpdate";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";

// The one "Update agents" run of this window (#2694). It takes the agents one
// at a time, each with one guarded backend request, and goes on while the
// dialog is closed. An agent the backend holds back waits until it rests:
// it is asked again once its Host reports a change and reads as resting, or
// after a minute. An agent found not running, or not known yet after its
// restart, stops the run there. The run looks at it again on its Host's
// reports and every few seconds, and goes on once it runs, or when the
// person goes on without it.

export interface AgentUpdateRow extends AgentUpdateCandidate {
	state: AgentUpdateRowState;
}

export interface AgentUpdateRunState {
	/** The run's agents, as listed; empty until a run starts. */
	rows: readonly AgentUpdateRow[];
	/** The agent the run stops at: not running, or not known yet. */
	stoppedAt: string | null;
	dialogOpen: boolean;
	/** The card was answered in this app session. */
	cardAnswered: boolean;
}

export interface AgentUpdateDependencies {
	/** One guarded restart: `updated`, or why not. */
	update(candidate: AgentUpdateCandidate): Promise<AgentUpdateRowState>;
	/** What an agent reads as now, without changing it: `sourceRevision`
	 * is the runtime its restart was asked to leave, if one was. */
	check(
		agentId: string,
		sourceRevision: number | null,
		message: string,
	): Promise<AgentUpdateRowState>;
	/** Start an agent the run found not running. */
	startAgain(agentId: string): Promise<AgentUpdateRowState>;
	/** The Host's report: its revision and what it reads as. */
	host(agentId: string): { revision?: string; resting: AgentUpdateRowState };
	/** Agents in a pane that has the focus. */
	focused(): ReadonlySet<string>;
	/** Calls `wake` on every Host report; returns the unsubscribe. */
	watchHosts(wake: () => void): () => void;
	now(): number;
}

/** How long a held-back agent waits before it is asked again although its
 * Host reported nothing new: text typed in the terminal changes no state
 * the app sees. A usage limit waits for its Host instead. */
export const AGENT_UPDATE_RETRY_MS = 60_000;
/** How long the agent the run stops at waits before it is looked at again
 * although its Host reported nothing new. */
export const AGENT_UPDATE_CHECK_MS = 10_000;
const RETRY_TICK_MS = 15_000;

const IDLE: AgentUpdateRunState = {
	rows: [],
	stoppedAt: null,
	dialogOpen: false,
	cardAnswered: false,
};

let state: AgentUpdateRunState = IDLE;
let dependencies: AgentUpdateDependencies | undefined;
const listeners = new Set<() => void>();
/** When each held-back agent was refused, and its Host's revision then. */
const heldBack = new Map<string, { at: number; revision?: string }>();
/** When the agent the run stops at was last looked at. */
let lastCheck: { agentId: string; at: number; revision?: string } | undefined;
/** "Start again" asked for these; the run takes them before anything else. */
const startAgainRequests = new Set<string>();
let driving = false;
let stopWatching: (() => void) | undefined;
let retryTimer: ReturnType<typeof setInterval> | undefined;

const errorText = (error: unknown) =>
	error instanceof Error ? error.message : String(error);
/** An error before the restart request: nothing was asked of the agent. */
const refused = (error: unknown): AgentUpdateRowState => ({
	kind: "refused",
	message: errorText(error),
});

function setState(next: AgentUpdateRunState): void {
	state = next;
	for (const listener of listeners) listener();
}

function setRow(agentId: string, rowState: AgentUpdateRowState): void {
	setState({
		...state,
		rows: state.rows.map((row) =>
			row.agentId === agentId ? { ...row, state: rowState } : row,
		),
	});
}

/** Records how a row ended; one that holds the run stops it there. */
function settleRow(
	deps: AgentUpdateDependencies,
	agentId: string,
	outcome: AgentUpdateRowState,
): void {
	setRow(agentId, outcome);
	if (holdsRun(outcome)) {
		lastCheck = {
			agentId,
			at: deps.now(),
			revision: deps.host(agentId).revision,
		};
		setState({ ...state, stoppedAt: agentId });
	} else if (state.stoppedAt === agentId) {
		setState({ ...state, stoppedAt: null });
	}
}

/** The run's next agent: one never asked, or one held back that may have
 * come to rest. */
function nextAgent(deps: AgentUpdateDependencies): AgentUpdateRow | undefined {
	const now = deps.now();
	const due = state.rows
		.filter((row) => {
			if (row.state.kind === "ready") return true;
			if (row.state.kind !== "waiting") return false;
			const held = heldBack.get(row.agentId);
			if (!held) return true;
			// A limit holds until the agent's next turn, which moves its Host
			// on; a minute alone changes nothing there.
			if (
				row.state.reason !== "agent_provider_limit" &&
				now - held.at >= AGENT_UPDATE_RETRY_MS
			)
				return true;
			const host = deps.host(row.agentId);
			return host.revision !== held.revision && host.resting.kind === "ready";
		})
		.map((row) => row.agentId);
	if (due.length === 0) return undefined;
	const first = updateOrder(due, deps.focused())[0];
	return state.rows.find((row) => row.agentId === first);
}

/** Looks again at the agent the run stops at, once its Host moved on or a
 * while passed. It started elsewhere, as with Resume in its pane, or turned
 * out to run: the run goes on. */
async function lookAgain(
	deps: AgentUpdateDependencies,
	agentId: string,
): Promise<void> {
	const row = state.rows.find((candidate) => candidate.agentId === agentId);
	if (!row || !holdsRun(row.state)) {
		setState({ ...state, stoppedAt: null });
		return;
	}
	const revision = deps.host(agentId).revision;
	const now = deps.now();
	if (
		lastCheck?.agentId === agentId &&
		lastCheck.revision === revision &&
		now - lastCheck.at < AGENT_UPDATE_CHECK_MS
	)
		return;
	lastCheck = { agentId, at: now, revision };
	const looked = row.state;
	const outcome = await deps
		.check(
			agentId,
			looked.kind === "checking" ? looked.sourceRevision : null,
			looked.kind === "checking" ? looked.message : "",
		)
		.catch(() => looked);
	// "Start again" or "Go on without it" came first.
	if (state.stoppedAt !== agentId || startAgainRequests.has(agentId)) return;
	settleRow(deps, agentId, outcome);
}

function settle(deps: AgentUpdateDependencies): void {
	const waiting =
		state.stoppedAt !== null ||
		startAgainRequests.size > 0 ||
		state.rows.some((row) => isPending(row.state));
	if (waiting && !stopWatching) {
		stopWatching = deps.watchHosts(() => void drive());
		retryTimer = setMaintenanceLaneInterval(
			() => void drive(),
			RETRY_TICK_MS,
			"agent-update",
		);
	} else if (!waiting) {
		stopWatching?.();
		stopWatching = undefined;
		if (retryTimer !== undefined) clearMaintenanceLaneInterval(retryTimer);
		retryTimer = undefined;
	}
}

/** The run's one loop: every restart, start and look goes through it, so
 * only one agent is ever being restarted. */
async function drive(): Promise<void> {
	const deps = dependencies;
	if (!deps || driving) return;
	driving = true;
	try {
		for (;;) {
			const again = startAgainRequests.values().next().value;
			if (again !== undefined) {
				const outcome = await deps
					.startAgain(again)
					.catch(
						(): AgentUpdateRowState => ({ kind: "start_failed", cause: null }),
					);
				startAgainRequests.delete(again);
				if (state.stoppedAt === again || !holdsRun(outcome)) {
					settleRow(deps, again, outcome);
				} else {
					setRow(again, outcome);
				}
				continue;
			}
			if (state.stoppedAt !== null) {
				const stoppedAt = state.stoppedAt;
				await lookAgain(deps, stoppedAt);
				if (state.stoppedAt === stoppedAt) break;
				continue;
			}
			const next = nextAgent(deps);
			if (next === undefined) break;
			const { agentId } = next;
			setRow(agentId, { kind: "updating" });
			const outcome = await deps.update(next).catch(refused);
			if (outcome.kind === "waiting") {
				heldBack.set(agentId, {
					at: deps.now(),
					revision: deps.host(agentId).revision,
				});
			} else {
				heldBack.delete(agentId);
			}
			settleRow(deps, agentId, outcome);
		}
	} finally {
		driving = false;
		settle(deps);
	}
}

/** Start the run on `candidates`, each from what its Host reads as. A run
 * that is going keeps its agents; a finished run's other rows stay listed. */
export function startAgentUpdate(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	if (isAgentUpdateRunning()) return;
	dependencies = deps;
	heldBack.clear();
	const fresh = new Map(
		candidates.map((candidate) => [
			candidate.agentId,
			{ ...candidate, state: deps.host(candidate.agentId).resting },
		]),
	);
	const listed = new Set(state.rows.map((row) => row.agentId));
	setState({
		...state,
		stoppedAt: null,
		cardAnswered: true,
		rows: [
			...state.rows.map((row) => fresh.get(row.agentId) ?? row),
			...[...fresh.values()].filter((row) => !listed.has(row.agentId)),
		],
	});
	void drive();
}

/** "Start again" on an agent the run found not running. The run stopped at
 * it goes on once it runs. */
export function startAgentAgain(agentId: string): void {
	const row = state.rows.find((candidate) => candidate.agentId === agentId);
	if (!dependencies || row?.state.kind !== "start_failed") return;
	startAgainRequests.add(agentId);
	setRow(agentId, { kind: "updating" });
	void drive();
}

/** "Go on without it": the run leaves the agent it stopped at as it is,
 * still listed with its Start again, and goes on with the others. */
export function goOnWithoutAgent(): void {
	const stopped = state.rows.find((row) => row.agentId === state.stoppedAt);
	if (stopped?.state.kind !== "start_failed") return;
	setState({ ...state, stoppedAt: null });
	void drive();
}

/** Some agent still waits, is being restarted, or stopped without starting. */
export function isAgentUpdateRunning(
	run: AgentUpdateRunState = state,
): boolean {
	return (
		run.stoppedAt !== null ||
		run.rows.some(
			(row) =>
				isPending(row.state) ||
				row.state.kind === "updating" ||
				row.state.kind === "checking",
		)
	);
}

export function openAgentUpdate(): void {
	setState({ ...state, dialogOpen: true, cardAnswered: true });
}

export function closeAgentUpdate(): void {
	if (state.dialogOpen) setState({ ...state, dialogOpen: false });
}

/** "Not now" on the card: it stays away for the rest of this app session. */
export function answerAgentUpdateCard(): void {
	if (!state.cardAnswered) setState({ ...state, cardAnswered: true });
}

export function getAgentUpdateRun(): AgentUpdateRunState {
	return state;
}

export function subscribeAgentUpdateRun(listener: () => void): () => void {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

export function resetAgentUpdateRunForTest(): void {
	stopWatching?.();
	stopWatching = undefined;
	if (retryTimer !== undefined) clearMaintenanceLaneInterval(retryTimer);
	retryTimer = undefined;
	state = IDLE;
	dependencies = undefined;
	heldBack.clear();
	startAgainRequests.clear();
	lastCheck = undefined;
	driving = false;
	listeners.clear();
}
