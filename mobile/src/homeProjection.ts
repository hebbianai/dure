import {
	type AgentRestFacts,
	isIdle,
	nextRestSightings,
	type RestSighting,
	restingSince,
} from "@/lib/agents/agentIdle";
import { isRecoveryHold } from "@/lib/agents/accountRecoveryContract";
import { resultRead } from "@/lib/agents/agentReadMarks";
import { compareWaitStart, hasResult } from "@/lib/agents/agentResult";
import { type AgentRowModel, agentRowModel } from "@/lib/agents/agentRowModel";
import {
	type AgentDisplayState,
	recoveryAdjustedDisplayState,
} from "@/lib/agents/agentStateModel";
import {
	type PendingApproval,
	parseAgentApprovalRequest,
} from "@/lib/agents/approvalRequest";
import {
	currentEpochFailure,
	type NeedsPerson,
	type NeedsPersonFailure,
	needsPersonOf,
} from "@/lib/agents/needsPerson";
import { TREE_FOLDS, type TreeFold } from "@/lib/agents/relations/endedFold";
import { presentedDisplayState } from "@/lib/hub/catalogDisplayState";
import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import type {
	SpacesFacetSource,
	SpacesFacetBucket,
} from "@/lib/spaces/spacesViewProjection";
import {
	groupSpacesRows,
	projectSpacesRows,
	spacesFilterChoices,
	spacesLocalDayStart,
	spacesRowFacets,
} from "@/lib/spaces/spacesViewProjection";
import {
	hasActiveSpacesFilters,
	type SpacesViewOptions,
} from "@/lib/spaces/spacesViewOptions";
import {
	agentKey,
	buildUnifiedListing,
	flattenRows,
	hubSessionKey,
	type UnifiedRow,
	type UnifiedSource,
} from "./allSessions";
import type { NeedsPersonStatus } from "./agentRowText";
import type { CensusModel } from "./censusView";
import { servesLastAnswer } from "./chat";
import { homeNodeOf, homeRelations, type HomeRowFold } from "./homeRelations";
import { hostGroupId } from "./hostAccounts";
import { type Arrangement, type Arrangements, arrangementsOf } from "./hostArrangement";
import { hostListing } from "./hostListing";
import { facetLabel } from "./homeViewLabels";
import { t } from "./i18n";
import { keyAskCards } from "./homeKeyAsk";
import { homeTalks } from "./homeTalks";
import type { RemoteSession } from "./sessions";
import { lifecycleDisplayState } from "./sessionRows";

export interface HomeRow extends SpacesFacetSource {
	readonly row: UnifiedRow;
	readonly pinned?: boolean;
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
	 * usage limit resets, while it waits for that. */
	readonly continuesAtMs?: number;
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
	/** How many messages unsent text at the agent's prompt holds while its
	 * computer waits on the person for that: the text is sent or cleared in
	 * the terminal, and a reply would be held too. */
	readonly heldPrompts?: number;
	/** How far the person has read the agent's turns, by its computer's
	 * backend: what was read on the computer counts here too. */
	readonly read?: SessionPresentation["read"];
	/**
	 * Why only a person can move it forward, from the shared needs-person
	 * authority; `needsPerson` is its reason, for the list's facets.
	 */
	readonly need?: NeedsPerson;
	/**
	 * The shared agent row: its needs-person status, the agents above it and
	 * what it manages. Every row `homeRows` returns has one.
	 */
	readonly agent?: AgentRowModel;
	/**
	 * The fold its whole tree goes in, Idle or Ended: the shared fold rule
	 * (`@/lib/agents/relations/endedFold`), decided over every row before any
	 * filter, as who manages whom is. Absent while the tree stays open.
	 */
	readonly fold?: HomeRowFold;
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

/** One of a group's folds: rows home keeps closed until the person opens it. */
interface HomeFold {
	/** What its open state is kept under, such as `idle:<group>`. */
	readonly key: string;
	readonly kind: TreeFold;
	readonly rows: readonly HomeRow[];
}

export interface HomeGroup {
	readonly key: string;
	readonly label: string;
	/** The person's pins first, then every row still open. */
	readonly rows: readonly HomeRow[];
	/** Below them, Idle then Ended (`TREE_FOLDS`), each possibly empty. A
	 * pinned row stays with the pins. */
	readonly folds: readonly HomeFold[];
}

/** One agent only a person can move forward, in home's Needs you section. */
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
	/**
	 * The server the agent runs on, as the shared row facets name its machine:
	 * where the person acts on it. Absent for an agent on the computer and for
	 * a server no name is known for.
	 */
	readonly server?: string;
}

/** One agent's result for the person, in home's Has a result section. */
export interface FinishedCard {
	readonly view: HomeRow;
	/** The computer that serves the agent's conversation: its answer is read there. */
	readonly source: Extract<UnifiedSource, { kind: "hub" }>;
	/** The agent (`agentKey`): what this phone keeps of it, its answer and
	 * that the person is done with it, is kept under this. */
	readonly key: string;
}

/** The most result cards home shows. More would push the list away. */
export const RECENTLY_FINISHED_LIMIT = 3;

/**
 * The most finished agents home considers for those cards. Only a read says
 * whether an agent's turn left an answer, and one that left none gives its
 * place to the next (`finalResponses.ts`); this bounds how far that goes.
 */
export const FINISHED_CANDIDATE_LIMIT = 9;

/**
 * The phone's has-a-result window: a result from the last 24 hours, measured
 * from the agent's last activity, that the person is not done with yet: not
 * read on the computer (`HomeRow.read`), nor here (`seenResults.ts`).
 */
export const RECENTLY_FINISHED_WINDOW_MS = 24 * 60 * 60 * 1000;

/**
 * The results the person is done with, by card key (`FinishedCard.key`): the
 * moment up to which they saw each agent's results with its screen up, or
 * dismissed its card. This phone keeps it (`seenResults.ts`).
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
	if (source.kind !== "hub") return undefined;
	return view.agentId ?? (source.session.agent_chat ? source.session.session_id : undefined);
}

/** One agent's mark in one turn count on one computer. */
export function readMarkKey(hubId: string, agentId: string, terminalEpoch: string): string {
	return JSON.stringify([hubId, agentId, terminalEpoch]);
}

/**
 * Whether the person is done with `view`'s result. Where its computer takes
 * marks, its read mark says so, in turns, raised by what this phone `sent`:
 * no clock plays a part (#2056). Where it takes none, or nobody marked the
 * count it is in, the phone's own record does (`seen`), beside a mark it
 * carries.
 */
function doneWith(
	view: HomeRow,
	key: string,
	seen: SeenResults,
	sent: SentReadMarks,
): boolean {
	const source = view.row.source;
	const agentId = markedAgentId(view);
	const read = view.read;
	if (source.kind === "hub" && source.session.mark_read === true && read && agentId) {
		const mine = sent.get(readMarkKey(source.hubId, agentId, read.terminalEpoch));
		const known = Math.max(read.readThrough ?? -1, mine ?? -1);
		const shared = resultRead(known < 0 ? read : { ...read, readThrough: known });
		if (shared !== undefined) return shared;
	}
	return resultRead(read) === true || seenHere(seen, key, view);
}

/**
 * Whether this phone's own record says the person is done with `view`'s
 * result. A dismissed one is known by its turn where its backend counts them:
 * the turn is the same whoever lists the agent, while a Host's own hub and a
 * computer may date it differently. By when it ended it is known only to a
 * row that tells no turn. A result seen on its agent's screen is always dated.
 */
export function seenHere(
	seen: SeenResults,
	key: string,
	view: Pick<HomeRow, "activityAt" | "read">,
): boolean {
	const endedAt = view.activityAt ?? 0;
	if (seenResult(seen, key, endedAt)) return true;
	return view.read
		? seen.has(dismissedTurnKey(key, view.read))
		: seenResult(seen, dismissedAtKey(key), endedAt);
}

/** One turn of the agent `key`, as [`SeenResults`] keeps a dismissed one. */
export function dismissedTurnKey(key: string, read: NonNullable<HomeRow["read"]>): string {
	return JSON.stringify([key, read.terminalEpoch, read.turns]);
}

/** When the agent `key`'s dismissed turn ended, beside that turn. */
export function dismissedAtKey(key: string): string {
	return JSON.stringify([key, "dismissed"]);
}

/** Whether the person is done with the result whose turn ended at `turnAt`:
 * the agent's next turn ends later, and brings its card back. */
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

/**
 * Every agent only a person can move forward — an approval, an answer, an
 * error or an unexpected exit — newest wait first.
 *
 * Membership is the shared needs-person authority's (`homeRows` puts its
 * verdict on each row), read across every group and filter: a wait in another
 * Space still waits. A row whose computer does not answer now is left out,
 * since its facts may be gone. One whose session cannot be opened is left out
 * too, except an unexpected exit: the exit is why it cannot be opened, and its
 * card leads to the session's details instead.
 */
export function needsYou(rows: readonly HomeRow[]): NeedsYouCard[] {
	const cards: NeedsYouCard[] = [];
	for (const view of rows) {
		const need = view.need;
		const status = view.agent?.status;
		if (
			!need ||
			!status ||
			status.kind === "result" ||
			!view.row.source.reachable
		)
			continue;
		if (need.reason !== "unexpected_exit" && !view.row.source.session.ready)
			continue;
		const approval = need.reason === "approval" ? answerableApproval(view) : undefined;
		const { environment, machine } = spacesRowFacets(view);
		const server = environment === "ssh" ? machine.label : undefined;
		cards.push({ view, status, ...(approval ? { approval } : {}), ...(server ? { server } : {}) });
	}
	return cards.sort(newestFirst((card) => card.view.need?.sinceMs));
}

/**
 * Whether the row's agent has a result since `sinceMs`. "Has a result" is the
 * shared predicate (`agentResult.ts`) over the desktop's display state: an
 * idle agent with nothing raised (`waiting`) finished the turn it ran. The
 * phone sees that only while the agent still waits: a session its computer
 * lists as ended has no result here, whatever the desktop last said. An
 * agent a person is needed for has none: it is in Needs you.
 */
function hasResultSince(
	view: Pick<
		HomeRow,
		"row" | "need" | "displayState" | "activityAt" | "provider" | "listedBy" | "continuesAtMs"
	>,
	sinceMs: number,
): boolean {
	return (
		!view.need &&
		view.continuesAtMs === undefined &&
		hasResult(
			{
				state: view.displayState,
				turnFinished:
					view.displayState === "waiting" && homeRowDisplayState(view) === "waiting",
				...(view.activityAt === undefined ? {} : { resultAtMs: view.activityAt }),
			},
			{ sinceMs },
		)
	);
}

/**
 * Whether the row's agent reports to another agent: its computer names an
 * Agent as its display manager, and home's relation forest keeps that manager
 * above it (`agent.path`). Its result is that agent's to read. An agent a
 * plain shell started, or whose manager this phone does not list, reports to
 * the person.
 */
function reportsToAgent(view: HomeRow): boolean {
	return view.managerAgentId !== undefined && (view.agent?.path?.length ?? 0) > 0;
}

/**
 * The results for the person from the last day, newest first: the agents
 * whose answers can fill home's cards (`FINISHED_CANDIDATE_LIMIT`).
 *
 * Read across every group and filter, as Needs you is: a result in another
 * Space is still the result the person came for (`hasResultSince`). An
 * agent's result that another agent reads (`reportsToAgent`), or that the
 * person is done with (`doneWith`), has no card: read anywhere, by its
 * backend's read mark, or seen here. An agent with no answer yet shows none
 * either. Only agents whose last answer the computer serves
 * (`servesLastAnswer`) are listed: the card shows it.
 */
export function recentlyFinished(
	rows: readonly HomeRow[],
	now: number,
	seen: SeenResults = new Map(),
	sent: SentReadMarks = new Map(),
): FinishedCard[] {
	const cards: FinishedCard[] = [];
	for (const view of rows) {
		const source = view.row.source;
		if (
			source.kind !== "hub" ||
			!source.reachable ||
			!source.session.ready ||
			!servesLastAnswer(source.session) ||
			view.activityAt === undefined ||
			reportsToAgent(view) ||
			!hasResultSince(view, now - RECENTLY_FINISHED_WINDOW_MS)
		)
			continue;
		const key = agentKey(source);
		if (!doneWith(view, key, seen, sent)) cards.push({ view, source, key });
	}
	return cards
		.sort(newestFirst((card) => card.view.activityAt))
		.slice(0, FINISHED_CANDIDATE_LIMIT);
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

/**
 * The state a row's computer reported for it while it answers: ended when
 * it lists the session as ended, whatever was said of it before (the Host's
 * own fact), else the desktop's word for the agent. Absent for a row it
 * reports no state for, such as a plain shell with no provider in it or a
 * session only an SSH census lists, and for any row while its computer is
 * quiet: it no longer vouches for cached work.
 */
function reportedDisplayState(
	view: Pick<HomeRow, "row" | "displayState" | "continuesAtMs">,
): AgentDisplayState | undefined {
	const source = view.row.source;
	if (!source.reachable) return undefined;
	if (lifecycleDisplayState(source.session.lifecycle) === "exited") return "exited";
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
	view: Pick<HomeRow, "row" | "displayState" | "provider" | "listedBy" | "continuesAtMs">,
): boolean {
	const source = view.row.source;
	return (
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
 * that.
 */
export function homeRowDisplayState(
	view: Pick<HomeRow, "row" | "displayState" | "provider" | "listedBy" | "continuesAtMs">,
): AgentDisplayState {
	const lifecycle = lifecycleDisplayState(view.row.source.session.lifecycle);
	if (lifecycle === "exited") return "exited";
	return reportedDisplayState(view) ?? (unreported(view) ? "unknown" : lifecycle);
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
type PresentedSession = Omit<SessionPresentation, "displayState"> & {
	readonly displayState?: AgentDisplayState;
};

/** What the rest rule reads of a row (`@/lib/agents/agentIdle`): only the
 * state its computer reported (`reportedDisplayState`). A row with none
 * makes no sighting: its lifecycle alone reads a running session's quiet
 * prompt as a rest, while the person may be typing into that shell. The
 * Host's starting or restoring stands for the client's lifecycle, which
 * decides only while the mark is unknown. */
function restFacts(view: HomeRow): AgentRestFacts {
	const source = view.row.source;
	return {
		key: homeNodeOf(view),
		state: reportedDisplayState(view),
		...(lifecycleDisplayState(source.session.lifecycle) === "connecting"
			? { lifecycle: "connecting" as const }
			: {}),
		...(view.activityAt === undefined ? {} : { activityAt: view.activityAt }),
	};
}

/**
 * This phone's rest sightings after it reads `model` at `nowMs`
 * (`nextRestSightings`), keyed as the relation forest keys its rows. The app
 * calls it each time what home lists changes, on any screen, and keeps the
 * result for its whole life. An agent listed twice is read from its first
 * row, as the forest reads it.
 */
export function nextHomeRests(
	previous: ReadonlyMap<string, RestSighting>,
	model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged">,
	nowMs: number,
): ReadonlyMap<string, RestSighting> {
	const facts = new Map<string, AgentRestFacts>();
	for (const view of homeViews(model).views) {
		const entry = restFacts(view);
		if (!facts.has(entry.key)) facts.set(entry.key, entry);
	}
	return nextRestSightings(previous, [...facts.values()], nowMs);
}

/** The pin and project a row on a full Host's account keeps from a computer's
 * sidebar (`hostArrangement.ts`). */
function lentTo(row: UnifiedRow, arranged: Arrangements): Omit<Arrangement, "from"> {
	const { from: _from, ...lent } = arranged.get(row.key) ?? { from: "" };
	return lent;
}

/** Every row home lists, with what the answering computers say about it. */
function homeViews(
	model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged">,
): { views: HomeRow[]; hidden: number } {
	const listing = buildUnifiedListing(model);
	const placed = model.layout.desktop_order.length > 0;
	const rows = placed
		? listing.groups.flatMap((group) => group.rows)
		: flattenRows(model);
	// What the answering computers say about each session, the first that
	// says it winning: a row that came by SSH still has the laptop's words.
	// Kept by row key (`rowKey`): a full Host's own hub speaks only of its
	// own account's rows, and while it answers with one only it speaks of it.
	const hosts = hostListing(model);
	const presentations = new Map<string, PresentedSession>();
	const failures = new Map<string, NeedsPersonFailure>();
	const listings = new Map<string, HubComputer>();
	/** The rows an answering computer has on itself, on none of its servers. */
	const own = new Set<string>();
	const arranged = arrangementsOf(model, hosts);
	for (const hub of model.hubs) {
		if (!hub.reachable) continue;
		for (const session of hub.sessions) {
			if (hosts.hidden(hub, session)) continue;
			const key = hubSessionKey(hosts, hub, session);
			if (!listings.has(key)) listings.set(key, { hubId: hub.hubId, label: hub.hubLabel });
			if (session.box_id === "this-laptop" && !session.presentation?.hostId) own.add(key);
			if (session.presentation && !presentations.has(key))
				presentations.set(key, {
					...session.presentation,
					displayState: presentedDisplayState(session.presentation),
				});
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
		const seat = row.hostGroup ? undefined : model.layout.placements[row.sessionId];
		const presentation = presentations.get(row.key);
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
		// the limit resets needs no one, as on the desktop.
		const need = needsPersonOf({
			displayState: presentation?.displayState,
			failure: failures.get(row.key),
			waitingSinceMs: presentation?.activityAt,
			continuesAtMs: presentation?.continuesAtMs,
		});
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
			...lentTo(row, arranged),
			desktopId: row.hostGroup ? hostGroupId(row.hostGroup) : seat?.desktop,
			desktopName: row.hostGroup ? row.hostGroup.label : seat?.desktop,
			branch: row.branch,
			...(need ? { need, needsPerson: need.reason } : {}),
			...(listings.has(row.key) ? { listedBy: listings.get(row.key) } : {}),
			row,
		};
	});
	return { views, hidden: placed ? listing.hidden : 0 };
}

/**
 * Every row home lists, as it draws them at `now`. `rests` are this phone's
 * rest sightings (`nextHomeRests`); without them nothing is idle.
 */
export function homeRows(
	model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged" | "rests">,
	now: number,
): { rows: HomeRow[]; hidden: number } {
	const { views, hidden } = homeViews(model);
	// A result keeps its tree open for the rest of the local day, as on the
	// desktop's Work list, so both fold the same trees.
	const today = spacesLocalDayStart(now);
	// Over every row, before any filter: a filter changes what is shown, not
	// who manages whom, nor which trees ended or rest. Only a computer that
	// answers can say a row ended or rests.
	const relations = homeRelations(
		views.map((view) => {
			const facts = restFacts(view);
			const since = restingSince(facts, model.rests?.get(facts.key));
			return {
				...view,
				ended: facts.state === "exited",
				...(isIdle(since, now) ? { idleSince: since } : {}),
				// A row its computer answers for but reports no state for, and
				// that nothing is starting: as idle as the agents it started.
				stateless:
					view.row.source.reachable &&
					facts.state === undefined &&
					facts.lifecycle === undefined,
				hasResult: hasResultSince(view, today),
			};
		}),
	);
	const silent = silentHubs(views);
	return {
		hidden,
		rows: views.map((view) => {
			const fold = relations.fold(view);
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
					...(isRecoveryHold(view.heldReason)
						? { heldReason: view.heldReason, heldAccount: view.heldAccount }
						: {}),
					switchingAccount: view.switchingAccount,
				}),
				...(fold ? { fold } : {}),
			};
		}),
	};
}

/** A group as home draws it: the pins, then the open rows, then each fold.
 * Idle trees come most recently rested first, so the one longest at rest is
 * last; ended trees keep the listing's order. */
function foldGroup(group: Omit<HomeGroup, "folds">): HomeGroup {
	const pins = group.rows.filter((row) => row.pinned === true);
	const rest = group.rows.filter((row) => row.pinned !== true);
	return {
		...group,
		rows: [...pins, ...rest.filter((row) => row.fold === undefined)],
		folds: TREE_FOLDS.map((kind) => ({
			key: `${kind}:${group.key}`,
			kind,
			rows: rest
				.filter((row) => row.fold?.kind === kind)
				.sort(
					(left, right) =>
						(right.fold?.restingSince ?? 0) - (left.fold?.restingSince ?? 0),
				),
		})),
	};
}

export function projectHome(
	model: Pick<
		CensusModel,
		"census" | "hubs" | "layout" | "held" | "arranged" | "rests" | "seenResults" | "sentReadMarks" | "said" | "firstTalk"
	>,
	options: SpacesViewOptions,
	now: number,
) {
	const universe = homeRows(model, now);
	const rows = projectSpacesRows(universe.rows, options);
	const groups: Omit<HomeGroup, "folds">[] = [];
	if (options.groupBy === "space" || options.groupBy === "repository") {
		const axis = options.groupBy;
		const grouped = new Map<
			string,
			{ key: string; label: string; rows: HomeRow[] }
		>();
		if (axis === "space") {
			for (const label of model.layout.desktop_order)
				grouped.set(label, { key: label, label: t(label), rows: [] });
		}
		for (const row of rows) {
			const facet = spacesRowFacets(row)[axis];
			const group = grouped.get(facet.value) ?? {
				key: facet.value,
				label: facet.label ?? t("common.unknown"),
				rows: [],
			};
			group.rows.push(row);
			grouped.set(facet.value, group);
		}
		groups.push(...grouped.values());
	} else {
		groups.push(
			...groupSpacesRows(rows, options.groupBy, now).map((group) => ({
				key: group.key,
				label: facetLabel(group.bucket as SpacesFacetBucket),
				rows: group.spaces,
			})),
		);
	}
	return {
		groups: (hasActiveSpacesFilters(options.filters)
			? groups.filter((group) => group.rows.length > 0)
			: groups).map(foldGroup),
		choices: spacesFilterChoices(universe.rows, options.filters),
		hidden: universe.hidden,
		filteredOut: rows.length === 0 && universe.rows.length > 0,
		needsYou: needsYou(universe.rows),
		keyAsks: keyAskCards(model.hubs),
		talks: homeTalks(model.said ?? [], universe.rows, model.firstTalk),
		finished: recentlyFinished(universe.rows, now, model.seenResults, model.sentReadMarks),
	};
}
