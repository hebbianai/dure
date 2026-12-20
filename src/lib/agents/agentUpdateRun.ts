import {
	type AgentUpdateCandidate,
	type AgentUpdateRowState,
	holdsRun,
	isPending,
	updateOrder,
} from "@/lib/agents/agentUpdate";

// The one "Update agents" run of this window (#2694). It takes the agents one
// at a time, each with one guarded backend request, and goes on while the
// dialog is closed. An agent the backend holds back waits until it rests:
// it is asked again once its Host reports a change and reads as resting, or
// after a minute. An agent found not running, or not known yet after its
// restart, stops the run there. The run looks at it again on its Host's
// reports and every few seconds, and goes on once it runs, or when the
// person goes on without it. One it went on without is still looked at when
// its Host reports a change, so it reads as updated once started elsewhere.
// With "Update agents after each update" on, the run takes each agent on an
// older Dure once per app session by itself, and its restart waits for the
// agent's scheduled tasks; "Update now" restarts one that has them as a
// person's click does.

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
	/** The release the run updates agents to by itself, once it took one in
	 * this app session. */
	automaticVersion: string | null;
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
	/** Records that `row`'s agent now runs `row.toVersion`, as its restart
	 * answered: it no longer counts as older. */
	restarted(row: AgentUpdateRow): void;
	/** The Host's report: its revision and what it reads as. */
	host(agentId: string): { revision?: string; resting: AgentUpdateRowState };
	/** Agents in a pane that has the focus. */
	focused(): ReadonlySet<string>;
	/** Calls `wake` on every Host report; returns the unsubscribe. */
	watchHosts(wake: () => void): () => void;
	/** Calls `wake` every few seconds; returns the stop. */
	tick(wake: () => void): () => void;
	now(): number;
}

/** How long a held-back agent waits before it is asked again although its
 * Host reported nothing new: text typed in the terminal changes no state
 * the app sees. A usage limit waits for its Host instead. */
export const AGENT_UPDATE_RETRY_MS = 60_000;
/** How long the agent the run stops at waits before it is looked at again
 * although its Host reported nothing new. */
export const AGENT_UPDATE_CHECK_MS = 10_000;

const IDLE: AgentUpdateRunState = {
	rows: [],
	stoppedAt: null,
	dialogOpen: false,
	cardAnswered: false,
	automaticVersion: null,
};

let state: AgentUpdateRunState = IDLE;
let dependencies: AgentUpdateDependencies | undefined;
const listeners = new Set<() => void>();
/** When each held-back agent was refused, and its Host's revision then. */
const heldBack = new Map<string, { at: number; revision?: string }>();
/** When each agent that holds was last looked at, and its Host's revision
 * then. */
const lastLook = new Map<string, { at: number; revision?: string }>();
/** Agents the person went on without: the run doesn't stop at them again. */
const wentOn = new Set<string>();
/** "Start again" asked for these; the run takes them before anything else. */
const startAgainRequests = new Set<string>();
/** Agents the run took by itself in this app session, by agent and release:
 * one that ended there is not taken again. */
const takenByItself = new Set<string>();
let driving = false;
let stopWatching: (() => void) | undefined;
let stopTicking: (() => void) | undefined;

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

/** Records how a row ended. One that holds stops the run there, unless the
 * person went on without it. */
function settleRow(
	deps: AgentUpdateDependencies,
	agentId: string,
	outcome: AgentUpdateRowState,
): void {
	setRow(agentId, outcome);
	if (outcome.kind === "updated") {
		const row = state.rows.find((one) => one.agentId === agentId);
		if (row) deps.restarted(row);
	}
	if (holdsRun(outcome)) {
		lastLook.set(agentId, {
			at: deps.now(),
			revision: deps.host(agentId).revision,
		});
		if (state.stoppedAt === null && !wentOn.has(agentId)) {
			setState({ ...state, stoppedAt: agentId });
		}
		return;
	}
	lastLook.delete(agentId);
	wentOn.delete(agentId);
	if (state.stoppedAt === agentId) setState({ ...state, stoppedAt: null });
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
			// on, and scheduled tasks until it rests again: a minute alone
			// changes nothing there.
			if (
				row.state.reason !== "agent_provider_limit" &&
				row.state.reason !== "scheduled_tasks" &&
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

/** Looks again at each agent that holds once its Host moved on, and at the
 * one the run stops at or not known yet also after a while. It started
 * elsewhere, as with Resume in its pane, or turned out to run: the row says
 * so, and a run stopped there goes on. "Start again" comes first. */
async function lookAgain(deps: AgentUpdateDependencies): Promise<void> {
	for (const row of state.rows) {
		if (startAgainRequests.size > 0) return;
		const looked = row.state;
		if (!holdsRun(looked)) continue;
		const { agentId } = row;
		const revision = deps.host(agentId).revision;
		const now = deps.now();
		const last = lastLook.get(agentId);
		const timed =
			(looked.kind === "checking" || state.stoppedAt === agentId) &&
			now - (last?.at ?? Number.NEGATIVE_INFINITY) >= AGENT_UPDATE_CHECK_MS;
		if (last && last.revision === revision && !timed) continue;
		lastLook.set(agentId, { at: now, revision });
		const outcome = await deps
			.check(
				agentId,
				looked.kind === "checking" ? looked.sourceRevision : null,
				looked.kind === "checking" ? looked.message : "",
			)
			.catch(() => looked);
		const current = state.rows.find((one) => one.agentId === agentId);
		// "Start again" came first.
		if (current?.state !== looked || startAgainRequests.has(agentId)) continue;
		// A red row stays red until a look says something sure.
		if (looked.kind === "start_failed" && outcome.kind === "checking") continue;
		settleRow(deps, agentId, outcome);
	}
}

/** Watches the Hosts while some agent waits, holds or is asked to start
 * again, and ticks while one of them is due without a Host report: not for
 * an agent the person went on without alone. */
function settle(deps: AgentUpdateDependencies): void {
	const timed =
		state.stoppedAt !== null ||
		startAgainRequests.size > 0 ||
		state.rows.some(
			(row) => isPending(row.state) || row.state.kind === "checking",
		);
	const watched = timed || state.rows.some((row) => holdsRun(row.state));
	if (watched && !stopWatching) {
		stopWatching = deps.watchHosts(() => void drive());
	} else if (!watched && stopWatching) {
		stopWatching();
		stopWatching = undefined;
	}
	if (timed && !stopTicking) {
		stopTicking = deps.tick(() => void drive());
	} else if (!timed && stopTicking) {
		stopTicking();
		stopTicking = undefined;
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
				settleRow(deps, again, outcome);
				continue;
			}
			await lookAgain(deps);
			if (startAgainRequests.size > 0) continue;
			if (state.stoppedAt !== null) break;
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

/** Takes `candidates` into the run, each from what its Host reads as, and
 * starts it when none is going. An agent the run has in hand keeps its row
 * and its wait; a finished row is taken again. */
function take(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	if (!isAgentUpdateRunning()) {
		dependencies = deps;
		heldBack.clear();
	}
	const run = dependencies ?? deps;
	const fresh = new Map(
		candidates
			.filter((candidate) => !agentUpdateRowInHand(candidate.agentId))
			.map((candidate) => [
				candidate.agentId,
				{ ...candidate, state: run.host(candidate.agentId).resting },
			]),
	);
	for (const agentId of fresh.keys()) heldBack.delete(agentId);
	const listed = new Set(state.rows.map((row) => row.agentId));
	setState({
		...state,
		rows: [
			...state.rows.map((row) => fresh.get(row.agentId) ?? row),
			...[...fresh.values()].filter((row) => !listed.has(row.agentId)),
		],
	});
	void drive();
}

/** "Update agents": the run takes `candidates`, also beside agents it has
 * already, as from their panes. A finished run's other rows stay listed. */
export function startAgentUpdate(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	if (!state.cardAnswered) setState({ ...state, cardAnswered: true });
	take(candidates, deps);
}

/** "Update agents after each update": the run takes the agents of
 * `candidates` it hasn't taken by itself in this app session, each restart
 * waiting for the agent's scheduled tasks. The card says how far it is. */
export function startAutomaticAgentUpdate(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	const key = (candidate: AgentUpdateCandidate) =>
		`${candidate.agentId}\0${candidate.toVersion}`;
	const fresh = candidates.filter(
		(candidate) =>
			!takenByItself.has(key(candidate)) &&
			!agentUpdateRowInHand(candidate.agentId),
	);
	if (fresh.length === 0) return;
	for (const candidate of fresh) takenByItself.add(key(candidate));
	setState({ ...state, automaticVersion: fresh[0]?.toVersion ?? null });
	take(
		fresh.map((candidate) => ({ ...candidate, scheduledWorkHolds: true })),
		deps,
	);
}

/** "Update now" on an agent whose scheduled tasks hold its restart: the run
 * restarts it as a person's click does, carrying them over. */
export function updateAgentNow(agentId: string): void {
	const row = state.rows.find((candidate) => candidate.agentId === agentId);
	if (row?.state.kind !== "waiting" || row.state.reason !== "scheduled_tasks")
		return;
	heldBack.delete(agentId);
	setState({
		...state,
		rows: state.rows.map((one) =>
			one === row
				? {
						...one,
						scheduledWorkHolds: false,
						state: { kind: "ready", scheduled: true },
					}
				: one,
		),
	});
	void drive();
}

/** Hands one agent to the run, as its pane's "Update to <release>" does: the
 * run asks for its restart in its turn, one agent at a time, and waits for
 * it to rest as for its own rows. Returns its row's state. */
export function addAgentUpdate(
	candidate: AgentUpdateCandidate,
	deps: AgentUpdateDependencies,
): AgentUpdateRowState {
	take([candidate], deps);
	const row = state.rows.find((one) => one.agentId === candidate.agentId);
	return row?.state ?? deps.host(candidate.agentId).resting;
}

/** The run has the agent in hand: not asked yet, waiting to rest, being
 * restarted, or not known yet. */
function heldByAgentUpdate(rowState: AgentUpdateRowState): boolean {
	return (
		isPending(rowState) ||
		rowState.kind === "updating" ||
		rowState.kind === "checking"
	);
}

/** The agent's row while the run has it in hand, or stops at it: asking
 * for it again changes nothing then. */
export function agentUpdateRowInHand(
	agentId: string,
	run: AgentUpdateRunState = state,
): AgentUpdateRow | undefined {
	return run.rows.find(
		(row) =>
			row.agentId === agentId &&
			(heldByAgentUpdate(row.state) || run.stoppedAt === agentId),
	);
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
	wentOn.add(stopped.agentId);
	setState({ ...state, stoppedAt: null });
	void drive();
}

/** Some agent still waits, is being restarted, or stopped without starting. */
export function isAgentUpdateRunning(
	run: AgentUpdateRunState = state,
): boolean {
	return (
		run.stoppedAt !== null ||
		run.rows.some((row) => heldByAgentUpdate(row.state))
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
	stopTicking?.();
	stopTicking = undefined;
	state = IDLE;
	dependencies = undefined;
	heldBack.clear();
	startAgainRequests.clear();
	takenByItself.clear();
	lastLook.clear();
	wentOn.clear();
	driving = false;
	listeners.clear();
}
