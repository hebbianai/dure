// The join half of the workspace flows (#1402, contract D0 4.7 and 5.2 to
// 5.5): inviting, answering and admitting as an owner, and joining from a
// link as a joiner. Pure over a port of the device client's join commands
// (`src/lib/ipc/teamFlows.ts`): it reads what they answer, keeps a snapshot
// of the invites, the waiting joins and this app's own joins, and asks again
// while something waits. Everything that decides is Rust's: the record, the
// randoms, the signatures, the system's prompt and every check of what a
// host sends. The rest of the flows' source composes this half with its own
// (workspaces, members, hosting).
import { readTeamError } from "@/lib/team/client/contract";
import { moment } from "@/lib/team/client/wireReaders";
import type {
	TeamFlowsActions,
	TeamInviteRole,
	TeamJoin,
	TeamJoinProgress,
	TeamLinkPreview,
	TeamOpenInvite,
	TeamWaitingJoin,
} from "@/lib/team/flows/flowsModel";
import type { OrganizationId, TeamOutcome } from "@/lib/team/teamModel";

/** The device client's join commands, each as it answers. */
export interface TeamJoinCalls {
	invite(
		organization: OrganizationId,
		role: TeamInviteRole,
		conversations: readonly string[],
	): Promise<unknown>;
	invites(organization: OrganizationId): Promise<unknown>;
	cancelInvite(organization: OrganizationId, key: string): Promise<unknown>;
	/** Who waits under this app's invites. Reading them is when the app
	 * answers those it may. */
	waiting(organization: OrganizationId): Promise<unknown>;
	admit(organization: OrganizationId, principal: string): Promise<unknown>;
	refuse(organization: OrganizationId, principal: string): Promise<unknown>;
	readLink(link: string): Promise<unknown>;
	join(link: string, displayName: string): Promise<unknown>;
	joins(): Promise<unknown>;
	confirmMatch(join: string): Promise<unknown>;
	cancelJoin(join: string): Promise<unknown>;
	dismissJoin(join: string): Promise<unknown>;
}

interface JoinFlowsSnapshot {
	invites: ReadonlyMap<OrganizationId, readonly TeamOpenInvite[]>;
	waiting: ReadonlyMap<OrganizationId, readonly TeamWaitingJoin[]>;
	/** This app's own joins, as Rust lists them, until each is taken off. */
	joins: readonly TeamJoin[];
}

type JoinFlowsActions = Pick<
	TeamFlowsActions,
	| "invite"
	| "cancelInvite"
	| "admit"
	| "refuse"
	| "readLink"
	| "join"
	| "confirmMatch"
	| "cancelJoin"
	| "dismissJoin"
>;

export interface JoinFlows {
	subscribe(listener: () => void): () => void;
	getSnapshot(): JoinFlowsSnapshot;
	actions: JoinFlowsActions;
	/** Reads a workspace's open invites and who waits under them. */
	refreshWorkspace(organization: OrganizationId): Promise<void>;
	/** Reads who waits under a workspace's invites again and again, while a
	 * window shows them; the returned function stops it. */
	followWaiting(organization: OrganizationId): () => void;
	/** Reads this app's joins, and again while one of them goes on. */
	refreshJoins(): Promise<void>;
	/** Stops every reading that waits. */
	dispose(): void;
}

/** How often a window reads again while something waits: as often as the
 * app asks the host for a waiting join (5.3 step 2). */
export const READ_AGAIN_MS = 3_000;

export interface Timers {
	set(run: () => void, ms: number): number;
	clear(handle: number): void;
}

const browserTimers: Timers = {
	set: (run, ms) => window.setTimeout(run, ms),
	clear: (handle) => window.clearTimeout(handle),
};

// --- reading what the device client answers --------------------------------

type Doc = Record<string, unknown>;

const record = (value: unknown): Doc | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Doc)
		: undefined;
const text = (value: unknown): value is string =>
	typeof value === "string" && value.length > 0;
const ROLES: readonly TeamInviteRole[] = ["member", "owner", "viewer"];
const role = (value: unknown): TeamInviteRole | undefined =>
	ROLES.find((each) => each === value);
const texts = (value: unknown): string[] | undefined =>
	Array.isArray(value) && value.every(text) ? value : undefined;

/** Each item that reads, in order; one that does not is left out. */
function each<T>(value: unknown, read: (item: unknown) => T | undefined): T[] {
	return Array.isArray(value) ? value.flatMap((item) => read(item) ?? []) : [];
}

function readInvite(value: unknown): TeamOpenInvite | undefined {
	const doc = record(value);
	const inviteRole = role(doc?.role);
	const conversations = texts(doc?.conversations);
	if (
		!doc ||
		!text(doc.key) ||
		!inviteRole ||
		!conversations ||
		!moment(doc.expiresAtMs)
	)
		return undefined;
	return {
		key: doc.key,
		role: inviteRole,
		conversations,
		expiresAtMs: doc.expiresAtMs,
	};
}

function readWaiting(value: unknown): TeamWaitingJoin | undefined {
	const doc = record(value);
	const joinRole = role(doc?.role);
	const stage =
		doc?.stage === "answered" || doc?.stage === "ready" ? doc.stage : undefined;
	if (
		!doc ||
		!text(doc.principal) ||
		!text(doc.displayName) ||
		!text(doc.handle) ||
		!joinRole ||
		!stage ||
		!moment(doc.expiresAtMs)
	)
		return undefined;
	const looksLike = each(doc.looksLike, (item) => {
		const alike = record(item);
		return alike && text(alike.name) && text(alike.handle)
			? { name: alike.name, handle: alike.handle }
			: undefined;
	});
	return {
		principal: doc.principal,
		displayName: doc.displayName,
		handle: doc.handle,
		role: joinRole,
		stage,
		looksLike,
		expiresAtMs: doc.expiresAtMs,
		...(text(doc.testCode) ? { testCode: doc.testCode } : {}),
	};
}

function readProgress(value: unknown): TeamJoinProgress | undefined {
	const doc = record(value);
	switch (doc?.stage) {
		case "joining":
		case "waiting":
			return { stage: doc.stage };
		case "code":
			return text(doc.code) && /^\d{6}$/.test(doc.code)
				? {
						stage: "code",
						code: doc.code,
						admitted: doc.admitted === true,
						matched: doc.matched === true,
					}
				: undefined;
		case "joined":
			return text(doc.organization)
				? { stage: "joined", organization: doc.organization }
				: undefined;
		case "ended":
			return text(doc.reason)
				? { stage: "ended", reason: doc.reason }
				: undefined;
		default:
			return undefined;
	}
}

function readJoin(value: unknown): TeamJoin | undefined {
	const doc = record(value);
	const progress = readProgress(doc?.progress);
	if (
		!doc ||
		!text(doc.id) ||
		!text(doc.organizationName) ||
		!text(doc.inviterName) ||
		!text(doc.displayName) ||
		!progress
	)
		return undefined;
	return {
		id: doc.id,
		organizationName: doc.organizationName,
		inviterName: doc.inviterName,
		displayName: doc.displayName,
		progress,
	};
}

function readPreview(value: unknown): { invite: TeamLinkPreview } | undefined {
	const doc = record(value);
	if (
		!doc ||
		!text(doc.organizationName) ||
		!text(doc.inviterName) ||
		!moment(doc.expiresAtMs)
	)
		return undefined;
	return {
		invite: {
			organizationName: doc.organizationName,
			inviterName: doc.inviterName,
			expiresAtMs: doc.expiresAtMs,
		},
	};
}

/** Whether a join goes on, so that what it shows can still change. */
function goesOn(join: TeamJoin): boolean {
	const { progress } = join;
	return (
		progress.stage === "joining" ||
		progress.stage === "waiting" ||
		(progress.stage === "code" && !(progress.admitted && progress.matched))
	);
}

/** A call's answer as the view's outcome: what it gave, when that reads,
 * or the reason it was not done. A call that throws never reaches a window
 * as anything else. */
/** What a device client's command answered, read by `read`, or why not. */
export async function outcome<Taken extends object>(
	request: () => Promise<unknown>,
	read: (value: unknown) => Taken | undefined,
): Promise<TeamOutcome<Taken>> {
	try {
		const taken = read(await request());
		return taken
			? { taken: true, ...taken }
			: { taken: false, notice: { reason: "unreadable" } };
	} catch (error) {
		return { taken: false, notice: readTeamError(error).refused };
	}
}

const done = () => ({});

export function createJoinFlows(
	calls: TeamJoinCalls,
	timers: Timers = browserTimers,
): JoinFlows {
	let snapshot: JoinFlowsSnapshot = {
		invites: new Map(),
		waiting: new Map(),
		joins: [],
	};
	const listeners = new Set<() => void>();
	const set = (change: Partial<JoinFlowsSnapshot>) => {
		snapshot = { ...snapshot, ...change };
		for (const listener of listeners) listener();
	};
	// Only the newest reading of each kind lands: an older one that answers
	// late changes nothing.
	const latest = new Map<string, number>();
	const ask = async <T>(
		kind: string,
		read: () => Promise<T>,
	): Promise<T | undefined> => {
		const mine = (latest.get(kind) ?? 0) + 1;
		latest.set(kind, mine);
		try {
			const value = await read();
			return latest.get(kind) === mine ? value : undefined;
		} catch {
			return undefined;
		}
	};
	let disposed = false;
	let joinsTimer: number | undefined;
	const waitingTimers = new Map<OrganizationId, number>();
	const followers = new Map<OrganizationId, number>();
	// Which reader of each workspace is the live one: a reading still out
	// from a reader that stopped never arms another.
	const readers = new Map<OrganizationId, number>();
	let nextReader = 0;

	const refreshInvites = async (organization: OrganizationId) => {
		const listed = await ask(`invites:${organization}`, () =>
			calls.invites(organization),
		);
		if (listed === undefined) return;
		const invites = new Map(snapshot.invites);
		invites.set(organization, each(listed, readInvite));
		set({ invites });
	};
	const refreshWaiting = async (organization: OrganizationId) => {
		const listed = await ask(`waiting:${organization}`, () =>
			calls.waiting(organization),
		);
		if (listed === undefined) return;
		const waiting = new Map(snapshot.waiting);
		waiting.set(organization, each(listed, readWaiting));
		set({ waiting });
	};
	const refreshJoins = async () => {
		const listed = await ask("joins", () => calls.joins());
		if (listed !== undefined) set({ joins: each(listed, readJoin) });
		if (joinsTimer !== undefined) timers.clear(joinsTimer);
		joinsTimer = undefined;
		if (!disposed && snapshot.joins.some(goesOn))
			joinsTimer = timers.set(() => void refreshJoins(), READ_AGAIN_MS);
	};
	const refreshWorkspace = async (organization: OrganizationId) => {
		await Promise.all([
			refreshInvites(organization),
			refreshWaiting(organization),
		]);
	};

	const actions: JoinFlowsActions = {
		invite: async (organization, draft) => {
			const made = await outcome(
				() => calls.invite(organization, draft.role, draft.conversations),
				(value) => {
					const doc = record(value);
					return doc && text(doc.link) && moment(doc.expiresAtMs)
						? { link: doc.link, expiresAtMs: doc.expiresAtMs }
						: undefined;
				},
			);
			void refreshInvites(organization);
			return made;
		},
		cancelInvite: async (organization, key) => {
			const cancelled = await outcome(
				() => calls.cancelInvite(organization, key),
				done,
			);
			void refreshInvites(organization);
			return cancelled;
		},
		admit: async (organization, principal) => {
			const admitted = await outcome(
				() => calls.admit(organization, principal),
				(value) => {
					const leftOut = texts(record(value)?.leftOut);
					return leftOut ? { leftOut } : undefined;
				},
			);
			void refreshWorkspace(organization);
			return admitted;
		},
		refuse: async (organization, principal) => {
			const refused = await outcome(
				() => calls.refuse(organization, principal),
				done,
			);
			void refreshWorkspace(organization);
			return refused;
		},
		readLink: (link) => outcome(() => calls.readLink(link), readPreview),
		join: async (link, displayName) => {
			const started = await outcome(
				() => calls.join(link, displayName),
				(value) => {
					const join = record(value)?.join;
					return text(join) ? { join } : undefined;
				},
			);
			// Kept also when it failed after frame 1: the join then shows as
			// ended, by its reason.
			void refreshJoins();
			return started;
		},
		confirmMatch: async (join) => {
			const confirmed = await outcome(() => calls.confirmMatch(join), done);
			void refreshJoins();
			return confirmed;
		},
		cancelJoin: async (join) => {
			const cancelled = await outcome(() => calls.cancelJoin(join), done);
			void refreshJoins();
			return cancelled;
		},
		dismissJoin: (join) => {
			void calls
				.dismissJoin(join)
				.catch(() => undefined)
				.then(() => refreshJoins());
		},
	};

	return {
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		getSnapshot: () => snapshot,
		actions,
		refreshWorkspace,
		followWaiting(organization) {
			const again = (reader: number) => {
				// Reuse the waiting poll. After expiry only the host can say
				// whether the place is free or another link has replaced it.
				const expired = snapshot.invites.get(organization)?.some((invite) => invite.expiresAtMs <= Date.now());
				const reading = expired ? refreshWorkspace(organization) : refreshWaiting(organization);
				void reading.then(() => {
					if (disposed || readers.get(organization) !== reader) return;
					waitingTimers.set(
						organization,
						timers.set(() => again(reader), READ_AGAIN_MS),
					);
				});
			};
			// One reader per workspace, however many follow it: it stops
			// when the last of them does.
			const following = followers.get(organization) ?? 0;
			followers.set(organization, following + 1);
			if (following === 0) {
				nextReader += 1;
				readers.set(organization, nextReader);
				again(nextReader);
			}
			let stopped = false;
			return () => {
				if (stopped) return;
				stopped = true;
				const left = (followers.get(organization) ?? 1) - 1;
				if (left > 0) {
					followers.set(organization, left);
					return;
				}
				followers.delete(organization);
				readers.delete(organization);
				const timer = waitingTimers.get(organization);
				if (timer !== undefined) timers.clear(timer);
				waitingTimers.delete(organization);
			};
		},
		refreshJoins,
		dispose() {
			disposed = true;
			if (joinsTimer !== undefined) timers.clear(joinsTimer);
			for (const timer of waitingTimers.values()) timers.clear(timer);
			waitingTimers.clear();
			followers.clear();
			listeners.clear();
		},
	};
}
