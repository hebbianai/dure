import { isRecoveryHold } from "@/lib/agents/accountRecoveryContract";
import { compareWaitStart } from "@/lib/agents/agentResult";
import { type AgentRowModel, agentRowModel, agentRowStatus } from "@/lib/agents/agentRowModel";
import {
	type AgentDisplayState,
	isFailedDisplayState,
	recoveryAdjustedDisplayState,
	restingMarkState,
	shownAgentState,
} from "@/lib/agents/agentStateModel";
import {
	type PendingApproval,
	parseAgentApprovalRequest,
} from "@/lib/agents/approvalRequest";
import { answerableQuestion, type PendingQuestion, parseAgentQuestionRequest } from "@/lib/agents/questionRequest";
import type { ResumeChoice } from "@/lib/agents/inputReason";
import {
	currentEpochFailure,
	type NeedsPerson,
	type NeedsPersonFailure,
	needsPersonOf,
} from "@/lib/agents/needsPerson";
import { presentedDisplayState } from "@/lib/hub/catalogDisplayState";
import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import { parseHeavyTurnWait } from "@/lib/work/heavyTurnWait";
import {
	parseSessionUnfinished,
	type SessionUnfinished,
} from "@/lib/work/unfinishedCopy";
import type { LiveTurn } from "./workingTurn";
import type { SpacesFacetSource } from "@/lib/spaces/spacesViewProjection";
import { spacesRowFacets } from "@/lib/spaces/spacesViewProjection";
import {
	allSessionRows,
	type RowRoute,
	hubSessionKey,
	type UnifiedRow,
} from "./allSessions";
import type { AgentChatLastFailure } from "./agentChat";
import { type HomeChatRequest, homeChatRequestFor } from "./agentChatPending";
import type { AgentChatPending } from "./agentChatPendingWire";
import { failureRowText, listedTurnFailure, type NeedsPersonStatus } from "./agentRowText";
import type { CensusModel } from "./censusView";
import { homeRelations } from "./homeRelations";
import { type HeldAccounts, hostGroupId } from "./hostAccounts";
import { type Arrangement, type Arrangements, arrangementsOf } from "./hostArrangement";
import { hostListing } from "./hostListing";
import type { RemoteSession } from "./sessions";
import { lifecycleDisplayState } from "./sessionRows";

export interface HomeRow extends SpacesFacetSource, LiveTurn {
	readonly row: UnifiedRow;
	/** The listing's shared lookup for matching a Host row to any of its pairings. */
	readonly pairings?: HeldAccounts["hubs"];
	readonly pinned?: boolean;
	readonly pinOrder?: number;
	readonly account?: SessionPresentation["account"];
	readonly detail?: string;
	/** Where the detail came from, as its computer says. */
	readonly detailSource?: string;
	/** The computer's Agent this row shows, and its display manager: an
	 * Agent, or the plain shell row by its session. */
	readonly agentId?: string;
	readonly managerAgentId?: string;
	readonly managerSessionId?: string;
	/** The person muted this agent's notifications, as its computer says. */
	readonly notificationsMuted?: boolean;
	/** When the computer's backend continues the agent by itself after its
	 * usage limit resets or a passing fault, while it waits for that. */
	readonly continuesAtMs?: number;
	/** That it goes on by itself after a fault that passes (#4529), as its
	 * computer says, and why it was cut off (`goesOnAfterFault`). */
	readonly recoveryFault?: SessionPresentation["recoveryFault"];
	readonly turnFailure?: ReturnType<typeof listedTurnFailure>;
	/** When the usage limit that stopped the agent resets: a terminal agent's
	 * that nothing continues by itself (#2170), also at Claude's own limit
	 * dialog (#4708), or a Chat agent's (#4588). */
	readonly limitResetsAtMs?: number;
	/** The model the agent can go on with while it stands on its model group's
	 * limit (#4621), as its computer chose it. */
	readonly goOnWithModel?: SessionPresentation["goOnWithModel"];
	/** Its change to such a model waits, and for what (#4621). */
	readonly modelChangeWaits?: SessionPresentation["modelChangeWaits"];
	/** It changed to such a model and the message to go on didn't reach it
	 * (#4621). */
	readonly goOnUntold?: SessionPresentation["goOnUntold"];
	/** Since when the agent rests (#3928), as its computer says: a message
	 * wakes it. */
	readonly restingSinceMs?: number;
	/** The hub last saw this session resting, so going offline must not show it as ended. */
	readonly rememberedResting?: true;
	readonly settledAtMs?: SessionPresentation["settledAtMs"];
	readonly stoppedAtMs?: SessionPresentation["stoppedAtMs"];
	/** Nobody knows yet how the agent's last turn in a cloud ended, as its
	 * computer says: one that ended keeps its place (#4607). */
	readonly cloudTurnUnconfirmed?: true;
	/** Why the computer's recovery keeps that waiting agent on its own
	 * account, and the account it waits for. A reason this phone does not
	 * know reads as a plain wait. */
	readonly heldReason?: SessionPresentation["heldReason"];
	readonly heldAccount?: string;
	/** The computer's recovery is moving the agent's expired sign-in to
	 * another account, so it reads connecting. */
	readonly switchingAccount?: true;
	/** The agent waits on a dialog its program shows in its terminal, as its
	 * computer says: it is answered in that terminal, not with a reply. */
	readonly terminalDialog?: true;
	/** The attention ID of the choice of how to resume a long conversation. */
	readonly resumeChoice?: string;
	/** How many messages unsent text at the agent's prompt holds while its
	 * computer waits on the person for that: the text is sent or cleared in
	 * the terminal, and a reply would be held too. */
	readonly heldPrompts?: number;
	/** How far the person has read the agent's turns, by its computer's
	 * backend: what was read on the computer counts here too. */
	readonly read?: SessionPresentation["read"];
	/** Quiet summary of an agent that stopped, ended, or rested without
	 * finishing its work (#4859). Only from a reachable hub backend. */
	readonly unfinished?: SessionUnfinished;
	/**
	 * Why only a person can move it forward, from the shared needs-person
	 * authority; `needsPerson` is its reason, for the list's facets.
	 */
	readonly need?: NeedsPerson;
	/** What it asks while that is still its lead's to answer, as its computer
	 * says (#4149): no one is needed yet, and the person may answer. */
	readonly asksLead?: NeedsPerson;
	/**
	 * The shared agent row: its needs-person status, the agents above it and
	 * what it manages. Every row `homeRows` returns has one.
	 */
	readonly agent?: AgentRowModel;
	/** The computer whose hub lists this session while it answers: the one
	 * that would send its state, whichever way the row opens. */
	readonly listedBy?: HubComputer;
	/**
	 * Its computer answers but reports no agent's state at all, which is
	 * said once above its rows (`silentComputers`) rather than on each one.
	 */
	readonly computerSilent?: true;
}

/** A computer by the hub that reaches it and the name the person paired it
 * under. */
export interface HubComputer {
	readonly hubId: string;
	readonly label: string;
}

/** What one agent asks or stopped on (`openRequests`). It needs the person
 * where its view has a `need`. */
export interface NeedsYouCard {
	readonly view: HomeRow;
	/** Why, as the shared needs-person authority and row model name it. */
	readonly status: NeedsPersonStatus;
	/**
	 * The approval the card answers in place: the computer carried what it
	 * asks and answers it from the phone (`approval_answer`). Without it the
	 * card opens the agent, where the person answers.
	 */
	readonly approval?: PendingApproval;
	/** The terminal agent's one-choice question the card answers in place
	 * (#2011): the computer carried it whole and takes its answer from the
	 * phone (`question_answer`). Any other opens the agent. */
	readonly question?: PendingQuestion;
	/** The choices this route accepts through its guarded question answer. */
	readonly resumeChoice?: {
		readonly attentionId: string;
		readonly choices: readonly ResumeChoice[];
		readonly remember: boolean;
	};
	/**
	 * The request a chat-owned agent waits on, read from its timeline
	 * (`homeChatRequests.ts`), when this card answers it in place (#2471):
	 * a permission request, or a single-choice question.
	 */
	readonly chatRequest?: HomeChatRequest;
	/** The failure a chat-owned agent in error stopped on, read from its
	 * timeline (`homeChatRequests.ts`): null once that said none, and absent
	 * until it was read. */
	readonly failure?: AgentChatLastFailure | null;
	/** The timeline read for an agent still listed in error shows a turn running now. */
	readonly turnRunning?: true;
	/**
	 * The server the agent runs on, as the shared row facets name its machine:
	 * where the person acts on it. Absent for an agent on the computer and for
	 * a server no name is known for.
	 */
	readonly server?: string;
}

/**
 * The results the person is done with, by agent (`agentKey`): the moment up
 * to which they saw each agent's results with its screen up. This phone keeps
 * it (`seenResults.ts`) and tells the agent's computer (`sharedReadMarks.ts`).
 */
export type SeenResults = ReadonlyMap<string, number>;

/**
 * The read marks this phone sent its computers (`sharedReadMarks.ts`), by
 * [`readMarkKey`]: the turn each reads through. They count before the
 * computer's next catalog carries them, as a mark only rises.
 */
export type SentReadMarks = ReadonlyMap<string, number>;

/** The agent a row's read mark is of: its own, or a chat-owned row's. */
export function markedAgentId(view: HomeRow): string | undefined {
	const source = view.row.source;
	if (source.kind !== "hub") return source.holder ? view.agentId : undefined;
	return view.agentId ?? (source.session.agent_chat ? source.session.session_id : undefined);
}

/** One agent's mark in one turn count on one computer. */
export function readMarkKey(hubId: string, agentId: string, terminalEpoch: string): string {
	return JSON.stringify([hubId, agentId, terminalEpoch]);
}

/**
 * Whether this phone's own record says the person is done with `view`'s
 * result: they saw its agent's screen after its turn ended.
 */
export function seenHere(
	seen: SeenResults,
	key: string,
	view: Pick<HomeRow, "activityAt">,
): boolean {
	return seenResult(seen, key, view.activityAt ?? 0);
}

/** Whether the person is done with the result whose turn ended at `turnAt`:
 * the agent's next turn ends later. */
export function seenResult(seen: SeenResults, key: string, turnAt: number): boolean {
	const done = seen.get(key);
	return done !== undefined && done >= turnAt;
}

/**
 * Newest first, by when each card's wait or result began. The desktop lists
 * them oldest first; the phone is glanced at for what just changed, so it reads
 * the same comparator the other way round. Equal starts fall back to title and
 * id, so every redraw keeps one order.
 */
function newestFirst<Card extends { readonly view: HomeRow }>(
	sinceOf: (card: Card) => number | undefined,
): (left: Card, right: Card) => number {
	return (left, right) =>
		compareWaitStart({ sinceMs: sinceOf(right) }, { sinceMs: sinceOf(left) }) ||
		left.view.row.title.localeCompare(right.view.row.title) ||
		left.view.row.sessionId.localeCompare(right.view.row.sessionId);
}

/**
 * The approval a row's computer carried, read with the same validator as the
 * Host's own record: anything malformed is absent and the agent is answered
 * where it runs, as before.
 */
function answerableApproval(view: HomeRow): PendingApproval | undefined {
	const source = view.row.source;
	if (source.kind !== "hub" || source.session.approval_answer !== true)
		return undefined;
	const carried: unknown = source.session.presentation?.approval;
	if (typeof carried !== "object" || carried === null) return undefined;
	const { attentionId, request } = carried as Record<string, unknown>;
	const parsed = parseAgentApprovalRequest(request);
	return typeof attentionId === "string" && attentionId && parsed
		? { attentionId, request: parsed }
		: undefined;
}

/** The question a row's computer carried, by the same rule. */
function questionToAnswer(view: HomeRow): PendingQuestion | undefined {
	const source = view.row.source;
	if (source.kind !== "hub" || source.session.question_answer !== true) return undefined;
	const carried: unknown = source.session.presentation?.question;
	if (typeof carried !== "object" || carried === null) return undefined;
	const { attentionId, request } = carried as Record<string, unknown>;
	const parsed = parseAgentQuestionRequest(request);
	return typeof attentionId === "string" && attentionId && parsed && answerableQuestion(parsed)
		? { attentionId, request: parsed }
		: undefined;
}

/** A different route may describe the menu but cannot vouch for its answers. */
function resumeMenu(view: HomeRow): NeedsYouCard["resumeChoice"] {
	const { source } = view.row;
	const attentionId = view.resumeChoice;
	if (view.terminalDialog !== true || typeof attentionId !== "string" || !attentionId ||
		(source.kind === "hub" && source.session.agent_chat)) return undefined;
	if (source.kind !== "hub" || source.session.question_answer !== true ||
		source.session.presentation?.resumeChoice !== attentionId) return { attentionId, choices: [], remember: false };
	const { rememberResume } = source.session.presentation;
	return {
		attentionId,
		choices: typeof rememberResume === "boolean" ? ["summary", "full"] : ["summary"],
		remember: rememberResume === true,
	};
}

/**
 * Every agent only a person can move forward — an approval, an answer, an
 * error or an unexpected exit — and each whose lead may still answer what it
 * asks (`asksLead`), which a person who opens it sees and may answer too.
 * Newest first.
 *
 * Membership is the shared needs-person authority's (`homeRows` puts its
 * verdict on each row), read across every group and filter: a wait in another
 * Space still waits. A row whose computer does not answer now is left out,
 * since its facts may be gone. One whose session cannot be opened is left out
 * too, except an unexpected exit: the exit is why it cannot be opened, and its
 * card leads to the session's details instead.
 */
export function openRequests(
	rows: readonly HomeRow[],
	chatPending?: Readonly<Record<string, readonly AgentChatPending[]>>,
	chatFailures?: Readonly<Record<string, AgentChatLastFailure | "running" | null>>,
): NeedsYouCard[] {
	const cards: NeedsYouCard[] = [];
	for (const view of rows) {
		const need = view.need ?? view.asksLead;
		const status = view.need ? view.agent?.status : agentRowStatus(need, undefined);
		if (
			!need ||
			!status ||
			status.kind === "result" ||
			!view.row.source.reachable
		)
			continue;
		if (need.reason !== "unexpected_exit" && !view.row.source.session.ready && !restsAfterFailure(view))
			continue;
		const approval = need.reason === "approval" ? answerableApproval(view) : undefined;
		const question = status.kind === "input" ? questionToAnswer(view) : undefined;
		const resumeChoice = status.kind === "input" && !question ? resumeMenu(view) : undefined;
		const chatRequest =
			view.row.source.kind === "hub" && view.row.source.session.agent_chat === true
				? homeChatRequestFor(status.kind, chatPending?.[view.row.key])
				: undefined;
		const rawFailure = status.kind === "error" ? chatFailures?.[view.row.key] : undefined;
		const failure = rawFailure === "running" ? undefined : rawFailure;
		const { environment, machine } = spacesRowFacets(view);
		const server = environment === "ssh" ? machine.label : undefined;
		cards.push({
			view,
			status,
			...(approval ? { approval } : {}),
			...(question ? { question } : {}),
			...(resumeChoice ? { resumeChoice } : {}),
			...(chatRequest ? { chatRequest } : {}),
			...(failure === undefined ? {} : { failure }),
			...(rawFailure === "running" ? { turnRunning: true as const } : {}),
			...(server ? { server } : {}),
		});
	}
	return cards.sort(newestFirst((card) => (card.view.need ?? card.view.asksLead)?.sinceMs));
}

/**
 * The Host's record of this session's unexpected exit, if it describes the
 * process running now. The shared authority makes that call
 * (`currentEpochFailure`); the session and workspace are the row's own, since
 * the server or the computer copied the record from the same session.
 */
function currentFailure(session: RemoteSession): NeedsPersonFailure | undefined {
	const failure = session.failure;
	if (!failure) return undefined;
	return currentEpochFailure({
		sessionId: session.session_id,
		workspaceId: session.workspace_id,
		terminalEpoch: session.terminal_epoch,
		failure: {
			sessionId: session.session_id,
			workspaceId: session.workspace_id,
			terminalEpoch: failure.terminal_epoch,
			code: failure.code,
			occurredUnixMs: failure.occurred_unix_ms,
		},
	});
}

/** The agent rests, and its last turn had failed (#3928): it needs its person
 * as it did before the rest, and writing to it wakes it. */
export function restsAfterFailure(view: Pick<HomeRow, "displayState" | "restingSinceMs">): boolean {
	return view.restingSinceMs !== undefined && isFailedDisplayState(view.displayState);
}

/**
 * The state a row's computer reported for it while it answers: ended when
 * it lists the session as ended, whatever was said of it before (the Host's
 * own fact), else the desktop's word for the agent. Absent for a row it
 * reports no state for, such as a plain shell with no provider in it or a
 * session only an SSH census lists, and for any row while its computer is
 * quiet: it no longer vouches for cached work.
 */
function reportedDisplayState(
	view: Pick<HomeRow, "row" | "displayState" | "continuesAtMs" | "restingSinceMs">,
): AgentDisplayState | undefined {
	const source = view.row.source;
	if (!source.reachable) return undefined;
	if (lifecycleDisplayState(source.session.lifecycle) === "exited")
		return shownAgentState(
			"exited",
			restsAfterFailure(view)
				? view.displayState === "limit"
					? "limit"
					: true
				: undefined,
		);
	return view.displayState
		? recoveryAdjustedDisplayState(view.displayState, view.continuesAtMs)
		: undefined;
}

/**
 * Whether the row is a running agent that an answering computer's hub lists
 * but reports no state for. Its lifecycle cannot tell work from a wait or a
 * finished turn, and a computer whose desktop is not its hub's screen
 * reports none (#1750). A plain shell has no state to report, and a session
 * only an SSH census lists never carries one: neither is a gap.
 */
function unreported(
	view: Pick<HomeRow, "row" | "displayState" | "provider" | "listedBy" | "continuesAtMs" | "restingSinceMs">,
): boolean {
	const source = view.row.source;
	return (
		view.restingSinceMs === undefined &&
		view.listedBy !== undefined &&
		source.reachable &&
		view.provider !== undefined &&
		lifecycleDisplayState(source.session.lifecycle) === "waiting" &&
		reportedDisplayState(view) === undefined
	);
}

/**
 * The state a row's mark shows: an ended session reads ended even from a
 * computer that went quiet, then what its computer reported, then unknown
 * for an agent it reports nothing for (`unreported`), else what the
 * lifecycle alone can say, so a session that is starting or restoring shows
 * that. An agent that rests reads idle, as on the desktop, while its computer
 * answers.
 */
export function homeRowDisplayState(
	view: Pick<HomeRow, "row" | "displayState" | "provider" | "listedBy" | "continuesAtMs" | "restingSinceMs" | "rememberedResting">,
): AgentDisplayState {
	const source = view.row.source;
	const lifecycle = lifecycleDisplayState(source.session.lifecycle);
	const state =
		reportedDisplayState(view) ??
		(lifecycle !== "exited" && unreported(view) ? "unknown" : lifecycle);
	if (!source.reachable && state === "exited" && view.rememberedResting) return "waiting";
	return restingMarkState(state, source.reachable ? view.restingSinceMs : undefined);
}

/** Why an agent was cut off and when it goes on by itself (#4529). Without a
 * time it goes on once its provider answers. */
export type FaultWait = NonNullable<SessionPresentation["recoveryFault"]> & { readonly atMs?: number };

/** The wait its computer lists for an agent, if any: a time that has passed
 * says no more. */
export function faultWait(
	{ recoveryFault, continuesAtMs }: Pick<SessionPresentation, "recoveryFault" | "continuesAtMs">,
	nowMs: number,
): FaultWait | undefined {
	return recoveryFault && { ...recoveryFault, ...(continuesAtMs !== undefined && continuesAtMs > nowMs ? { atMs: continuesAtMs } : {}) };
}

/** That the row's agent goes on by itself after a fault that passes. */
export function goesOnAfterFault(view: HomeRow, nowMs: number): FaultWait | undefined {
	return view.row.source.reachable && homeRowDisplayState(view) === "waiting" ? faultWait(view, nowMs) : undefined;
}

/**
 * The hubs whose computers report no agent's state at all: each lists a
 * running agent, and sends a state for none of its agents. A state the
 * computer sent counts, not one its lifecycle alone says: a hub with no
 * screen still lists an ended session as ended. One agent without a state
 * beside others that have one is that agent's gap, not its computer's.
 */
function silentHubs(views: readonly HomeRow[]): ReadonlySet<string> {
	const silent = new Set<string>();
	const reporting = new Set<string>();
	for (const view of views) {
		const hub = view.listedBy;
		if (!hub || view.provider === undefined) continue;
		if (unreported(view)) silent.add(hub.hubId);
		else if (view.displayState !== undefined) reporting.add(hub.hubId);
	}
	for (const hub of reporting) silent.delete(hub);
	return silent;
}

/** The computers that report no agent's state among `rows`, each once, in
 * the order they come: what a list of these rows says once above them. */
export function silentComputers(rows: readonly HomeRow[]): HubComputer[] {
	const computers = new Map<string, HubComputer>();
	for (const view of rows) {
		const hub = view.listedBy;
		if (view.computerSilent && hub && !computers.has(hub.hubId)) computers.set(hub.hubId, hub);
	}
	return [...computers.values()];
}

/** A presentation as this phone reads it: the catalog's display state
 * resolved back to the one the desktop derived (`presentedDisplayState`). */
type PresentedSession = Omit<SessionPresentation, "displayState" | "turnFailure"> & {
	readonly turnFailure?: HomeRow["turnFailure"];
	readonly displayState?: AgentDisplayState;
};

/** The pin and project a row on a full Host's account keeps from a computer's
 * sidebar (`hostArrangement.ts`). */
function lentTo(row: UnifiedRow, arranged: Arrangements): Omit<Arrangement, "from"> {
	const { from: _from, ...lent } = arranged.get(row.key) ?? { from: "" };
	return lent;
}

/**
 * Every row home lists, with what the answering computers say about it: those
 * a computer's sidebar seats in its Spaces, in their order, then every other.
 * The Work list stands every agent whatever its Space (#3089), and so does
 * all that reads these rows: an alert's answer finds its card here.
 */
function homeViews(model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged">): HomeRow[] {
	const rows = allSessionRows(model);
	// What the answering computers say about each session, the first that
	// says it winning: a row that came by SSH still has the laptop's words.
	// Kept by row key (`rowKey`): a full Host's own hub speaks only of its
	// own account's rows, and while it answers with one only it speaks of it.
	const hosts = hostListing(model);
	const presentations = new Map<string, SessionPresentation & LiveTurn>();
	const rememberedAgentIds = new Map<string, string>();
	const rememberedResting = new Set<string>();
	const failures = new Map<string, NeedsPersonFailure>();
	const listings = new Map<string, HubComputer>();
	/** The rows an answering computer has on itself, on none of its servers. */
	const own = new Set<string>();
	const arranged = arrangementsOf(model, hosts);
	for (const hub of model.hubs) {
		for (const session of hub.sessions) {
			if (hosts.hidden(hub, session)) continue;
			const key = hubSessionKey(hosts, hub, session);
			if (session.presentation?.agentId && !rememberedAgentIds.has(key))
				rememberedAgentIds.set(key, session.presentation.agentId);
			if (session.presentation?.restingSinceMs !== undefined)
				rememberedResting.add(key);
		}
		if (!hub.reachable) continue;
		for (const session of hub.sessions) {
			if (hosts.hidden(hub, session)) continue;
			const key = hubSessionKey(hosts, hub, session);
			if (!listings.has(key)) listings.set(key, { hubId: hub.hubId, label: hub.hubLabel });
			if (session.box_id === "this-laptop" && !session.presentation?.hostId) own.add(key);
			if (session.presentation && !presentations.has(key))
				presentations.set(key, hub.turnClock
					? { ...session.presentation, turnClock: hub.turnClock }
					: session.presentation);
			const failure = failures.has(key) ? undefined : currentFailure(session);
			if (failure) failures.set(key, failure);
		}
	}
	// A server's own record, for a row this phone's SSH listing brings while
	// that server answers; a computer's word above comes first.
	for (const { key, source } of rows) {
		if (source.kind !== "ssh" || !source.reachable || failures.has(key)) continue;
		const failure = currentFailure(source.session);
		if (failure) failures.set(key, failure);
	}
	const views = rows.map((row): HomeRow => {
		const source = row.source;
		const seat = row.hostGroup ? undefined : model.layout.placements[row.key];
		const shown = presentations.get(row.key);
		const parsedHeavyTurnWait = shown ? parseHeavyTurnWait(shown.heavyTurnWait) : undefined;
		const presentedState = shown ? presentedDisplayState(shown) : undefined;
		const canShowHeavyTurnWait =
			parsedHeavyTurnWait !== undefined &&
			shown?.restingSinceMs === undefined &&
			shown?.continuesAtMs === undefined &&
			shown?.recoveryFault === undefined;
		const displayState: AgentDisplayState | undefined =
			presentedState === "waiting" && canShowHeavyTurnWait ? "working" : presentedState;
		const presentation: PresentedSession | undefined = shown && {
			...shown,
			quietSinceMs: presentedState === "working" && source.reachable ? shown.quietSinceMs : undefined,
			heavyTurnWait:
				displayState === "working" && canShowHeavyTurnWait ? parsedHeavyTurnWait : undefined,
			displayState,
			turnFailure: shown.displayState === "error" ? listedTurnFailure(shown.turnFailure) : undefined,
			unfinished: parseSessionUnfinished(shown.unfinished),
		};
		// A row on a Host's account is on that Host, whichever way it came:
		// it keeps its machine, and its place, when the way changes.
		const holder = source.holder;
		const remote =
			holder !== undefined ||
			(source.kind === "ssh"
				? !own.has(row.key)
				: source.session.box_id !== "this-laptop");
		// The server its computer last named, for while that computer is away.
		const last = source.kind === "hub" ? source.session.presentation : undefined;
		// The phone sees no wait begin, so a wait is dated by the agent's
		// last activity: the moment it stopped to wait. An exit is dated by
		// the Host. An error the computer's backend continues by itself after
		// the limit resets needs no one, as on the desktop, and neither does a
		// request the agent's lead may still answer.
		const wait = {
			displayState: presentation?.displayState,
			failure: failures.get(row.key),
			waitingSinceMs: presentation?.activityAt,
			continuesAtMs: presentation?.continuesAtMs,
		};
		const need = needsPersonOf({ ...wait, waitsForLead: presentation?.waitsForLead });
		const asksLead = need ? undefined : presentation?.waitsForLead && needsPersonOf(wait);
		return {
			kind: remote ? "ssh" : "term",
			hostId: holder
				? holder.hubId
				: !remote
					? last?.hostId
					: source.kind === "ssh"
						? source.serverId
						: source.session.box_id,
			hostLabel: holder
				? holder.label
				: source.kind === "ssh"
					? source.serverLabel
					: (last?.hostId && last.hostLabel) ||
						source.session.box_label ||
						source.hubLabel,
			projectId: row.project || undefined,
			projectName: row.project || undefined,
			provider:
				row.agent !== "other"
					? row.agent
					: source.session.provider_id === "local-shell"
						? undefined
						: source.session.provider_id,
			...presentation,
			...(presentation?.agentId === undefined && rememberedAgentIds.has(row.key) ? { agentId: rememberedAgentIds.get(row.key) } : {}),
			...(rememberedResting.has(row.key) ? { rememberedResting: true as const } : {}),
			// A hub route must vouch for its own conversation, even if the
			// first computer to describe this session used a different route.
			...(source.kind === "hub" && last !== shown && {
				...(last && last.agentId === shown?.agentId && last.displayState === shown?.displayState
					? { settledAtMs: last.settledAtMs, stoppedAtMs: last.stoppedAtMs }
					: { settledAtMs: undefined, stoppedAtMs: undefined }),
			}),
			...(presentation && restsAfterFailure(presentation) && {
				settledAtMs: undefined,
				stoppedAtMs: undefined,
				unfinished: undefined,
			}),
			...(asksLead ? { asksLead, displayState: "waiting" as const } : {}),
			...lentTo(row, arranged),
			desktopId: row.hostGroup ? hostGroupId(row.hostGroup) : seat?.desktop,
			desktopName: row.hostGroup ? row.hostGroup.label : seat?.desktop,
			branch: row.branch,
			...(need ? { need, needsPerson: need.reason } : {}),
			...(listings.has(row.key) ? { listedBy: listings.get(row.key) } : {}),
			...(source.kind === "hub" && source.account ? { pairings: model.held?.hubs } : {}),
			row,
		};
	});
	return views;
}

/** Every row home lists. */
export function homeRows(model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged">): {
	rows: HomeRow[];
} {
	const views = homeViews(model);
	// Over every row, before any filter: a filter changes what is shown, not
	// who manages whom.
	const relations = homeRelations(views);
	const silent = silentHubs(views);
	return {
		rows: views.map((view) => {
			return {
				...view,
				...(view.listedBy && silent.has(view.listedBy.hubId) && unreported(view)
					? { computerSilent: true as const }
					: {}),
				agent: agentRowModel({
					agentId: view.agentId ?? view.row.sessionId,
					title: view.row.title,
					state: view.displayState,
					needsPerson: view.need,
					projectName: view.projectName,
					spaceName: view.desktopName,
					path: relations.path(view),
					managed: relations.managed(view),
					continuesAtMs: view.continuesAtMs,
					limitResetsAtMs: view.limitResetsAtMs,
					restingSinceMs: view.row.source.reachable ? view.restingSinceMs : undefined,
					...(isRecoveryHold(view.heldReason)
						? { heldReason: view.heldReason, heldAccount: view.heldAccount }
						: {}),
					switchingAccount: view.switchingAccount,
				}),
			};
		}),
	};
}

/** The stop reported by a reachable route. A future reset takes precedence. */
export function sessionStop(routes: readonly RowRoute[]): { limitResetsAtMs?: number; failureText?: string } {
	let failure: HomeRow["turnFailure"];
	let atLimit: boolean | undefined;
	let limitResetsAtMs: number | undefined;
	for (const { hub, session } of routes) {
		const shown = session.presentation;
		if (!hub.reachable || !shown || !isFailedDisplayState(presentedDisplayState(shown)) || shown.continuesAtMs) continue;
		if (!failure || failure.row === "agents.chat.lifecycle.turn_failed") {
			failure = listedTurnFailure(shown.turnFailure) ?? failure;
		}
		atLimit ||= shown.atLimit === true;
		limitResetsAtMs ??= shown.limitResetsAtMs;
	}
	return atLimit === undefined ? {} : { limitResetsAtMs, failureText: failureRowText(failure, atLimit) };
}
