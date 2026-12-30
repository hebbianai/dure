import {
	type AgentUpdateCandidate,
	type AgentUpdateRowState,
	type AgentUpdateWaitReason,
	holdsRun,
	isPending,
	updateOrder,
	waitsForBackgroundWork,
} from "@/lib/agents/agentUpdate";
import {
	type AgentUpdateAsk,
	type AgentUpdateAsks,
	askedFor,
	finishUpText,
	notRestartedText,
	startAgainText,
} from "@/lib/agents/agentUpdateAsk";
import { agentUpdateRefusal } from "@/lib/agents/agentUpdateRefusal";
import type { BackgroundProcessV1 } from "../../../cli/lib/contracts/agent-runtime.mjs";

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
// An agent whose background work holds its restart can be asked to end it
// (#2822): once per release, when its own turn is over; one the run took by
// itself after 10 minutes. Once it restarted,
// however that came, it is told to start that work again.
// The run also restarts one agent for the person (`restart`), so that only one
// is ever restarted: it waits as the others do, never stops the run, and
// leaves it once answered.

export interface AgentUpdateRow extends AgentUpdateCandidate {
	state: AgentUpdateRowState;
	/** The agent's finished update, which Update agents still lists while the
	 * person only restarts the agent. */
	finished?: AgentUpdateRow;
}

export interface AgentUpdateRunState {
	/** The run's agents, as listed; empty until a run starts. */
	rows: readonly AgentUpdateRow[];
	/** The agent the run stops at: not running, or not known yet. */
	stoppedAt: string | null;
	dialogOpen: boolean;
	/** The card was answered in this app session. */
	cardAnswered: boolean;
	/** The compact background-progress indicator was dismissed for this run. */
	progressHidden: boolean;
	/** The run took agents by itself in this app session. */
	automatic: boolean;
}

/** Whether a message went to the agent; if not, over unsent text, or for
 * another reason. */
export type AgentUpdateMessageOutcome = "sent" | "unsent_text" | "not_sent";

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
	/** The terminal session the agent runs, none once it is removed or a Chat,
	 * and its Host's report: the revision, what it reads as, and whether the
	 * agent itself has `reported` in that session, by its hooks or by its own
	 * status line at rest. */
	host(agentId: string): {
		session?: string;
		revision?: string;
		reported?: boolean;
		resting: AgentUpdateRowState;
	};
	/** What agents were asked and not yet told, kept over an app restart. */
	asks(): AgentUpdateAsks;
	/** Records what an agent was asked; `null` forgets it. */
	setAsk(agentId: string, ask: AgentUpdateAsk | null): void;
	/** Writes `text` to the agent's prompt in `session`, never into unsent
	 * text, a question or a dialog there. */
	message(
		agentId: string,
		session: string,
		text: string,
	): Promise<AgentUpdateMessageOutcome>;
	/** Tells the person how the restart they asked of one agent ended, or what
	 * it waits for when the backend first holds it back. */
	restartAnswered(row: AgentUpdateRow, answer: AgentUpdateRowState): void;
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
/** Longest wait between retries when an agent's restart keeps failing with
 * no specific busy reason (`reason: null`, such as `host_reports_change`) at
 * the same Host session and revision. */
export const AGENT_UPDATE_RETRY_MAX_MS = 4 * 60 * 60_000;
/** How long the agent the run stops at waits before it is looked at again
 * although its Host reported nothing new. */
export const AGENT_UPDATE_CHECK_MS = 10_000;
/** How often the restart of an agent that was asked, or that the run is to
 * ask, may be refused for no known reason before its row ends; the count
 * starts again with the ask. */
const AGENT_UPDATE_REFUSALS = 3;
/** How long an agent the run took by itself may wait for its background work
 * before it is asked to end it. */
export const AGENT_UPDATE_ASK_MS = 10 * 60_000;

const IDLE: AgentUpdateRunState = {
	rows: [],
	stoppedAt: null,
	dialogOpen: false,
	cardAnswered: false,
	progressHidden: false,
	automatic: false,
};

let state: AgentUpdateRunState = IDLE;
let dependencies: AgentUpdateDependencies | undefined;
const listeners = new Set<() => void>();
/** When each held-back agent was refused, its Host's session and revision
 * then, what it waited for, and how many identical unnamed refusals occurred
 * in a row at that Host state. */
const heldBack = new Map<
	string,
	{
		at: number;
		session?: string;
		revision?: string;
		reason: AgentUpdateWaitReason | null;
		refusals: number;
	}
>();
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
const takenKey = ({ agentId, toVersion }: AgentUpdateCandidate) =>
	`${agentId}\0${toVersion}`;
/** When to ask each agent to end its background work: at once for one the
 * person wants asked; for one the run took by itself (`byItself`), 10 minutes
 * after the run first found it held so, while the setting is on. Turns in
 * between don't move that time, or an agent its own monitor wakes every few
 * minutes would never be asked: a due ask waits until the agent rests. An
 * agent taken anew starts without one. */
const askAt = new Map<string, { at: number; byItself: boolean }>();
/** "Update agents after each update" is on, as the main window last said. */
let askingByItself = false;
/** The agent's ask, while one would go out: the run's own only while the
 * setting is on. */
const pendingAsk = (agentId: string) => {
	const ask = askAt.get(agentId);
	return ask && (askingByItself || !ask.byItself) ? ask : undefined;
};
const askDue = (agentId: string, now: number) =>
	(pendingAsk(agentId)?.at ?? Number.POSITIVE_INFINITY) <= now;
/** How often each of them was refused its restart for no known reason. */
const refusals = new Map<string, number>();
/** Agents the message to start again didn't reach, with their session and
 * its Host's revision then: it is sent again once either changes. */
const untold = new Map<string, { session: string; revision: string }>();
let driving = false;
let stopWatching: (() => void) | undefined;
let stopTicking: (() => void) | undefined;

/** An error before the restart request: nothing was asked of the agent. */
const refused = (agentId: string, error: unknown): AgentUpdateRowState => ({
	kind: "refused",
	message: agentUpdateRefusal(agentId, error),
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

/** What a row says of `outcome`, beside what the agent was asked: background
 * work it was asked to end, or a restart it wasn't told of. The agent ends
 * its work for the restart, so one refused for no known reason, which may
 * pass, is tried again, but not without end; so is one the run is to ask,
 * which an ended row would never ask. */
function withAsk(
	deps: AgentUpdateDependencies,
	agent: AgentUpdateCandidate,
	outcome: AgentUpdateRowState,
): AgentUpdateRowState {
	const asked = askedFor(deps.asks()[agent.agentId], agent);
	if (waitsForBackgroundWork(outcome) && asked)
		return { kind: "waiting", reason: "asked_to_finish", message: "" };
	if (
		outcome.kind === "refused" &&
		outcome.message === "" &&
		(asked || pendingAsk(agent.agentId)) &&
		deps.host(agent.agentId).session === agent.sessionId
	) {
		const refused = (refusals.get(agent.agentId) ?? 0) + 1;
		refusals.set(agent.agentId, refused);
		if (refused < AGENT_UPDATE_REFUSALS)
			return { kind: "waiting", reason: "trying_again", message: "" };
	}
	return outcome.kind === "updated" && deps.asks()[agent.agentId]
		? { ...outcome, untold: true }
		: outcome;
}

const UNSENT_TEXT: AgentUpdateRowState = {
	kind: "waiting",
	reason: "controller_input_pending",
	message: "",
};

/** Asks `row`'s agent to end its background work. One with unsent text says
 * so here, as the backend names its background work first, and is asked when
 * the run next looks and finds its prompt free. */
async function askToFinish(
	deps: AgentUpdateDependencies,
	row: AgentUpdateRow,
): Promise<void> {
	const { agentId, sessionId, toVersion } = row;
	const outcome = await deps.message(agentId, sessionId, finishUpText(row));
	if (outcome === "unsent_text") {
		setRow(agentId, UNSENT_TEXT);
		return;
	}
	askAt.delete(agentId);
	if (outcome === "not_sent") {
		heldBack.delete(agentId);
		return;
	}
	refusals.delete(agentId);
	deps.setAsk(agentId, { sessionId, version: toVersion });
	setRow(agentId, withAsk(deps, row, row.state));
}

/** The next agent to ask: one that is due, that the backend holds back for
 * its background work, and that its Host reads at rest by now. One whose
 * Host reads a turn or a draft says so, and is asked once it rests. */
function nextAsk(deps: AgentUpdateDependencies): AgentUpdateRow | undefined {
	const now = deps.now();
	for (const row of state.rows) {
		const { agentId } = row;
		if (!waitsForBackgroundWork(row.state)) continue;
		if (row.scheduledWorkHolds && !askAt.has(agentId))
			askAt.set(agentId, { at: now + AGENT_UPDATE_ASK_MS, byItself: true });
		if (!askDue(agentId, now)) continue;
		const { resting } = deps.host(agentId);
		if (waitsForBackgroundWork(resting)) return row;
		if (resting.kind === "waiting")
			setRow(agentId, withAsk(deps, row, resting));
	}
	return undefined;
}

/** Tells each agent that was asked and has restarted since, or can't be, to
 * start its work again, once its Host reads it at rest; a restarted one only
 * once it reported its own start in its new session, by its hooks or its
 * status line, since it may not take keys before. A first prompt its Host
 * would hold instead is lost unheard when anything else goes in first. A
 * message that wasn't sent is sent again when the Host reports a change.
 * Until it is told, its row says Dure tells it. */
async function tellRestarted(deps: AgentUpdateDependencies): Promise<void> {
	const rowOf = (agentId: string) =>
		state.rows.find((row) => row.agentId === agentId);
	for (const [agentId, ask] of Object.entries(deps.asks())) {
		const { session, revision, reported, resting } = deps.host(agentId);
		const restarted = session !== ask.sessionId;
		if (!restarted && rowOf(agentId)?.state.kind !== "refused") continue;
		const last = untold.get(agentId);
		// Removed, or a Chat by now: no terminal to tell.
		let told = session === undefined;
		if (
			session !== undefined &&
			revision !== undefined &&
			(reported || !restarted) &&
			(last?.session !== session || last.revision !== revision) &&
			(resting.kind === "ready" || waitsForBackgroundWork(resting))
		) {
			const row = rowOf(agentId);
			const outcome = await deps.message(
				agentId,
				session,
				restarted
					? startAgainText(
							row?.toVersion,
							row?.state.kind === "updated"
								? row.state.agreed?.notice
								: undefined,
						)
					: notRestartedText(),
			);
			told = outcome === "sent";
			untold.set(agentId, { session, revision });
		}
		if (told) {
			untold.delete(agentId);
			deps.setAsk(agentId, null);
		}
		const row = rowOf(agentId);
		if (row?.state.kind === "updated" && !row.state.untold === !told) {
			const { untold: _, ...updated } = row.state;
			setRow(agentId, withAsk(deps, row, updated));
		}
	}
}

/** Takes a person's restart out of the run and puts back the finished update
 * it stood in for. A restart that `ended` well updated the agent too. */
function dropRestart(agentId: string, ended?: AgentUpdateRowState): void {
	heldBack.delete(agentId);
	lastLook.delete(agentId);
	setState({
		...state,
		rows: state.rows.flatMap((row) => {
			if (row.agentId !== agentId) return [row];
			if (!row.finished) return [];
			return ended?.kind === "updated"
				? [{ ...row.finished, state: ended }]
				: [row.finished];
		}),
	});
}

/** Records how a row ended. One that holds stops the run there, unless the
 * person went on without it. A person's own restart leaves the run instead,
 * once it is known how it ended. */
function settleRow(
	deps: AgentUpdateDependencies,
	agentId: string,
	outcome: AgentUpdateRowState,
): void {
	const restart = state.rows.find((row) => row.agentId === agentId && row.restart);
	if (restart && !isPending(outcome) && outcome.kind !== "checking") {
		dropRestart(agentId, outcome);
		deps.restartAnswered(restart, outcome);
		return;
	}
	setRow(agentId, outcome);
	if (holdsRun(outcome)) {
		lastLook.set(agentId, {
			at: deps.now(),
			revision: deps.host(agentId).revision,
		});
		if (state.stoppedAt === null && !wentOn.has(agentId) && !restart) {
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
			// changes nothing there. Repeated unnamed refusals (`reason: null`,
			// such as `host_reports_change`) back off exponentially until the
			// Host session or revision changes.
			const retryMs =
				row.state.reason === null
					? Math.min(
							AGENT_UPDATE_RETRY_MS * 2 ** Math.min(held.refusals - 1, 8),
							AGENT_UPDATE_RETRY_MAX_MS,
						)
					: AGENT_UPDATE_RETRY_MS;
			if (
				row.state.reason !== "agent_provider_limit" &&
				row.state.reason !== "scheduled_tasks" &&
				now - held.at >= retryMs
			)
				return true;
			const host = deps.host(row.agentId);
			return (
				(host.session !== held.session || host.revision !== held.revision) &&
				host.resting.kind === "ready"
			);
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
		settleRow(deps, agentId, withAsk(deps, row, outcome));
	}
}

/** Watches the Hosts while some agent waits, holds, is asked to start again
 * or is still to be told that it restarted, and ticks while one of them is
 * due without a Host report: not for an agent the person went on without
 * alone. */
function settle(deps: AgentUpdateDependencies): void {
	const timed =
		state.stoppedAt !== null ||
		startAgainRequests.size > 0 ||
		state.rows.some(
			(row) => isPending(row.state) || row.state.kind === "checking",
		);
	const watched =
		timed ||
		state.rows.some((row) => holdsRun(row.state)) ||
		Object.keys(deps.asks()).length > 0;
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
			await tellRestarted(deps);
			if (startAgainRequests.size > 0) continue;
			if (state.stoppedAt !== null) break;
			const next = nextAgent(deps);
			if (next === undefined) {
				const toAsk = nextAsk(deps);
				if (toAsk === undefined) break;
				await askToFinish(deps, toAsk);
				continue;
			}
			const { agentId } = next;
			setRow(agentId, { kind: "updating" });
			const rawOutcome = await deps
				.update(next)
				.catch((error: unknown) => refused(next.agentId, error));
			if (next.stopBackgroundWork) {
				// Clear the one-shot override so later automatic retries keep
				// waiting safely if the restart was refused (for example because
				// a foreground turn or unsent draft appeared in between).
				setState({
					...state,
					rows: state.rows.map((row) =>
						row.agentId === agentId
							? { ...row, stopBackgroundWork: false, stopProcesses: undefined }
							: row,
					),
				});
				if (rawOutcome.kind === "updated") {
					deps.setAsk(agentId, {
						sessionId: next.sessionId,
						version: next.toVersion,
					});
				}
			}
			const outcome = withAsk(deps, next, rawOutcome);
			if (outcome.kind === "waiting") {
				// The Host's report, which the person heard, leaves out what only
				// the backend knows, such as unsent text.
				if (next.restart && !heldBack.has(agentId))
					deps.restartAnswered(next, outcome);
				const host = deps.host(agentId);
				const previous = heldBack.get(agentId);
				const sameUnnamedRefusal =
					outcome.reason === null &&
					previous?.reason === null &&
					previous.session === host.session &&
					previous.revision === host.revision;
				heldBack.set(agentId, {
					at: deps.now(),
					session: host.session,
					revision: host.revision,
					reason: outcome.reason,
					refusals: sameUnnamedRefusal ? previous.refusals + 1 : 1,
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
 * and its wait; a finished row is taken again. An update asked of an agent
 * that waits for the person's restart makes that restart the update. */
function take(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	if (!isAgentUpdateRunning()) {
		dependencies = deps;
		heldBack.clear();
	}
	const run = dependencies ?? deps;
	const updates = new Map(
		candidates
			.filter((candidate) => !candidate.restart)
			.map((candidate) => [candidate.agentId, candidate]),
	);
	if (state.rows.some((row) => row.restart && updates.has(row.agentId))) {
		setState({
			...state,
			rows: state.rows.map((row) => {
				const update = row.restart && updates.get(row.agentId);
				return update ? { ...update, state: row.state } : row;
			}),
		});
	}
	const fresh = new Map(
		candidates
			.filter((candidate) => !agentUpdateRowInHand(candidate.agentId))
			.map((candidate) => [
				candidate.agentId,
				{
					...candidate,
					state: withAsk(run, candidate, run.host(candidate.agentId).resting),
				},
			]),
	);
	for (const agentId of fresh.keys()) {
		heldBack.delete(agentId);
		refusals.delete(agentId);
		askAt.delete(agentId);
	}
	const listed = new Set(state.rows.map((row) => row.agentId));
	if (fresh.size > 0) {
		setState({
			...state,
			rows: [
				...state.rows.map((row) => {
					const taken = fresh.get(row.agentId);
					return taken?.restart ? { ...taken, finished: row } : (taken ?? row);
				}),
				...[...fresh.values()].filter((row) => !listed.has(row.agentId)),
			],
		});
	}
	void drive();
}

/** "Update agents": the run takes `candidates`, also beside agents it has
 * already, as from their panes. A finished run's other rows stay listed. */
export function startAgentUpdate(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	if (!state.cardAnswered || state.progressHidden) {
		setState({ ...state, cardAnswered: true, progressHidden: false });
	}
	take(candidates, deps);
}

/** "Ask {count} to finish": the run takes `candidates` as Update agents does,
 * and asks each one whose background work holds its restart to end it. */
export function askAgentsToFinish(
	candidates: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
): void {
	startAgentUpdate(candidates, deps);
	for (const candidate of candidates) {
		askAt.set(candidate.agentId, { at: deps.now(), byItself: false });
		takenByItself.add(takenKey(candidate));
	}
}

/** The run takes agents on an older Dure by itself, each once per app
 * session: those asked to end their background work, since they were told
 * that Dure restarts them, and with `all` ("Update agents after each update")
 * every one, each restart waiting for the agent's scheduled tasks. The card
 * says how far it is. One asked agent that restarted meanwhile is told. */
export function startAutomaticAgentUpdate(
	older: readonly AgentUpdateCandidate[],
	deps: AgentUpdateDependencies,
	all: boolean,
): void {
	askingByItself = all;
	const asks = deps.asks();
	const fresh = older.filter(
		(candidate) =>
			(all || asks[candidate.agentId] !== undefined) &&
			!takenByItself.has(takenKey(candidate)) &&
			!agentUpdateRowInHand(candidate.agentId),
	);
	if (fresh.length === 0 && Object.keys(asks).length === 0) return;
	for (const candidate of fresh) takenByItself.add(takenKey(candidate));
	if (all && fresh.length > 0 && !state.automatic)
		setState({ ...state, automatic: true });
	take(
		fresh.map((candidate) => ({
			...candidate,
			scheduledWorkHolds: all && asks[candidate.agentId] === undefined,
		})),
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
	askAt.delete(agentId);
	setState({
		...state,
		progressHidden: false,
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

/** "Restart anyway" on an agent whose background work holds its restart:
 * queues a one-shot restart over that background work once its foreground
 * turn is over, then asks the restarted session to start its background work
 * again. `stopProcesses` are the processes the person read and agreed to
 * lose; the restart stops no other. */
export function restartAgentOverBackgroundWork(
	candidate: AgentUpdateCandidate,
	deps: AgentUpdateDependencies,
	stopProcesses: readonly BackgroundProcessV1[] = [],
): void {
	if (!isAgentUpdateRunning()) {
		dependencies = deps;
		heldBack.clear();
	}
	const { agentId } = candidate;
	heldBack.delete(agentId);
	askAt.delete(agentId);
	refusals.delete(agentId);
	const existing = state.rows.find((row) => row.agentId === agentId);
	const nextRow: AgentUpdateRow = {
		// A restart the person asked for becomes the update, as in `take`.
		...(existing && !existing.restart ? existing : candidate),
		scheduledWorkHolds: false,
		stopBackgroundWork: true,
		stopProcesses,
		state: { kind: "ready", scheduled: false },
	};
	setState({
		...state,
		cardAnswered: true,
		progressHidden: false,
		rows: existing
			? state.rows.map((row) => (row.agentId === agentId ? nextRow : row))
			: [...state.rows, nextRow],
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

/** "Don't restart": takes back a restart the person asked for, while the
 * agent still waits for it. */
export function cancelAgentRestart(agentId: string): void {
	const row = state.rows.find((one) => one.agentId === agentId);
	if (!row?.restart || !isPending(row.state)) return;
	dropRestart(agentId);
	void drive();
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
		run.rows.some(
			({ state }) =>
				heldByAgentUpdate(state) ||
				(state.kind === "updated" && state.waitingForAnswer),
		)
	);
}

export function openAgentUpdate(): void {
	setState({
		...state,
		dialogOpen: true,
		cardAnswered: true,
		progressHidden: false,
	});
}

export function closeAgentUpdate(): void {
	if (state.dialogOpen) setState({ ...state, dialogOpen: false });
}

/** "Not now" or Close on the card: stays away for the rest of this app session. */
export function answerAgentUpdateCard(): void {
	if (!state.cardAnswered || !state.progressHidden) {
		setState({ ...state, cardAnswered: true, progressHidden: true });
	}
}

/** Hides the compact bottom-right progress indicator without cancelling the
 * background update run. Reopening the dialog or starting a new action shows
 * it again while updates are still running. */
export function hideAgentUpdateProgress(): void {
	if (!state.progressHidden) setState({ ...state, progressHidden: true });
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
	askAt.clear();
	askingByItself = false;
	refusals.clear();
	untold.clear();
	lastLook.clear();
	wentOn.clear();
	driving = false;
	listeners.clear();
}
