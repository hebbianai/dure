import {
	type AgentUpdateCandidate,
	type AgentUpdateRowState,
	isPending,
	updateOrder,
} from "@/lib/agents/agentUpdate";

// The one "Update agents" run of this window (#2694). It takes the agents one
// at a time, each with one guarded backend request, and goes on while the
// dialog is closed. An agent the backend holds back waits until it rests:
// it is asked again once its Host reports a change and reads as resting, or
// after a minute. An agent that stopped and didn't start stops the run.

export interface AgentUpdateRow extends AgentUpdateCandidate {
	state: AgentUpdateRowState;
}

export interface AgentUpdateRunState {
	/** The run's agents, as listed; empty until a run starts. */
	rows: readonly AgentUpdateRow[];
	/** The agent that stopped and didn't start, which stops the run. */
	stoppedAt: string | null;
	dialogOpen: boolean;
	/** The card was answered in this app session. */
	cardAnswered: boolean;
}

export interface AgentUpdateDependencies {
	/** One guarded restart: `updated`, or why not. */
	update(agentId: string): Promise<AgentUpdateRowState>;
	/** Start an agent that stopped and didn't start. */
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
 * Host reported nothing new: a usage limit or text typed in the terminal
 * changes no state the app sees. */
export const AGENT_UPDATE_RETRY_MS = 60_000;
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
let driving = false;
let stopWatching: (() => void) | undefined;
let retryTimer: ReturnType<typeof setInterval> | undefined;

const errorText = (error: unknown) =>
	error instanceof Error ? error.message : String(error);
const refused = (error: unknown): AgentUpdateRowState => ({
	kind: "refused",
	message: errorText(error),
});
const didNotStart = (error: unknown): AgentUpdateRowState => ({
	kind: "start_failed",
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

/** The run's next agent: one never asked, or one held back that may have
 * come to rest. */
function nextAgent(deps: AgentUpdateDependencies): string | undefined {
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
	return updateOrder(due, deps.focused())[0];
}

function settle(deps: AgentUpdateDependencies): void {
	const waiting =
		state.stoppedAt === null && state.rows.some((row) => isPending(row.state));
	if (waiting && !stopWatching) {
		stopWatching = deps.watchHosts(() => void drive());
		retryTimer = setInterval(() => void drive(), RETRY_TICK_MS);
	} else if (!waiting) {
		stopWatching?.();
		stopWatching = undefined;
		if (retryTimer !== undefined) clearInterval(retryTimer);
		retryTimer = undefined;
	}
}

async function drive(): Promise<void> {
	const deps = dependencies;
	if (!deps || driving) return;
	driving = true;
	try {
		for (
			let agentId = state.stoppedAt === null ? nextAgent(deps) : undefined;
			agentId !== undefined;
			agentId = state.stoppedAt === null ? nextAgent(deps) : undefined
		) {
			setRow(agentId, { kind: "updating" });
			const outcome = await deps.update(agentId).catch(refused);
			if (outcome.kind === "waiting") {
				heldBack.set(agentId, {
					at: deps.now(),
					revision: deps.host(agentId).revision,
				});
			} else {
				heldBack.delete(agentId);
			}
			setRow(agentId, outcome);
			if (outcome.kind === "start_failed") {
				setState({ ...state, stoppedAt: agentId });
			}
		}
	} finally {
		driving = false;
		settle(deps);
	}
}

/** Start the run on `candidates`, each from what its Host reads as. A run
 * that is going keeps its agents. */
export function startAgentUpdate(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	if (isAgentUpdateRunning()) return;
	dependencies = deps;
	heldBack.clear();
	setState({
		...state,
		stoppedAt: null,
		cardAnswered: true,
		rows: candidates.map((candidate) => ({
			...candidate,
			state: deps.host(candidate.agentId).resting,
		})),
	});
	void drive();
}

/** Start again the agent the run stopped at; once it runs, the run goes on. */
export async function startAgentAgain(agentId: string): Promise<void> {
	const deps = dependencies;
	if (!deps || state.stoppedAt !== agentId || driving) return;
	driving = true;
	setRow(agentId, { kind: "updating" });
	let outcome: AgentUpdateRowState;
	try {
		outcome = await deps.startAgain(agentId).catch(didNotStart);
	} finally {
		driving = false;
	}
	setRow(agentId, outcome);
	if (outcome.kind !== "start_failed") {
		setState({ ...state, stoppedAt: null });
		void drive();
	}
}

/** Some agent still waits, is being restarted, or stopped without starting. */
export function isAgentUpdateRunning(
	run: AgentUpdateRunState = state,
): boolean {
	return (
		run.stoppedAt !== null ||
		run.rows.some(
			(row) => isPending(row.state) || row.state.kind === "updating",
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
	if (retryTimer !== undefined) clearInterval(retryTimer);
	retryTimer = undefined;
	state = IDLE;
	dependencies = undefined;
	heldBack.clear();
	driving = false;
	listeners.clear();
}
