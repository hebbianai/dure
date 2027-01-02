// The catch-up after the app was closed or a watch gap (#1631): what came
// while this app was not watching and still waits for the person, in a
// thread too (#1938). Where to read for it follows this computer's marks
// (`chatAlertMarks.ts`) and the person's read position; what alerts
// follows the live rule.
import {
	type ChatAlertCandidate,
	linkedQuestionChannel,
	listedAlert,
	type UncountedAlerts,
} from "@/lib/team/chatAlerts";
import type { AlertMarks, KeptAlertMarks } from "@/lib/team/chatAlertMarks";
import type {
	TeamAnswer,
	TeamQuery,
	TeamRange,
	TeamRefused,
} from "@/lib/team/client/contract";
import { notServed } from "@/lib/team/client/reads";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type {
	ConversationId,
	OrganizationId,
	TeamMessage,
} from "@/lib/team/teamModel";
import { unreadForPerson } from "@/lib/team/teamUnread";

/** The most conversations one catch-up reads; the rest are counted from
 * the list. */
export const MAX_CAUGHT_UP = 20;
/** The messages a catch-up reads in one page of a conversation, replies
 * among them. */
export const CAUGHT_UP_PAGE = 50;
/** The most pages a catch-up reads in one conversation, back from its
 * newest message toward the mark: what came before them is not read. */
export const CAUGHT_UP_PAGES = 4;
/** How soon a window not sending alerts asks again, as it may become the
 * one that does (its main window closed), and how soon a conversation a
 * catch-up could not read is tried again. */
export const CATCH_UP_RETRY_MS = 30_000;

/** One conversation to read, past `after`. */
interface CatchUpRead {
	conversation: ConversationId;
	after: number;
}

export interface CatchUpPlan {
	reads: CatchUpRead[];
	/** What waits in the conversations past `MAX_CAUGHT_UP`, as the list
	 * counts it. */
	rest: { messages: number; conversations: number };
}

/** Each conversation marked at its newest message: a first run's marks,
 * and a done catch-up's. */
export function newestMarks(
	state: WorkspaceState,
): Map<ConversationId, number> {
	return new Map(
		[...state.listed].map(([id, listed]) => [id, listed.conversation.lastSeq]),
	);
}

/** Where a catch-up reads: each listed conversation, in the list's order,
 * with messages past both its mark and the person's read position and
 * something there for the person, as the unread count has it. One with no
 * mark counts from the read position. */
export function catchUpPlan(
	state: WorkspaceState,
	marks: AlertMarks,
	nowMs: number,
): CatchUpPlan {
	const reads: CatchUpRead[] = [];
	const rest = { messages: 0, conversations: 0 };
	const link = linkedQuestionChannel(state);
	for (const [conversation, listed] of state.listed) {
		const after = Math.max(marks.get(conversation) ?? 0, listed.lastReadSeq);
		const newer = listed.conversation.lastSeq - after;
		if (newer <= 0) continue;
		const waiting = Math.min(unreadForPerson(listed, nowMs, link?.conversation === conversation), newer);
		if (waiting === 0) continue;
		if (reads.length < MAX_CAUGHT_UP) reads.push({ conversation, after });
		else {
			rest.messages += waiting;
			rest.conversations += 1;
		}
	}
	return { reads, rest };
}

/** What one read page brings past `after` that alerts the person, by the
 * live rule as `state` reads now. */
export function caughtUpAlerts(
	messages: readonly TeamMessage[],
	after: number,
	state: WorkspaceState,
	nowMs: number,
): ChatAlertCandidate[] {
	return messages.flatMap((message) =>
		message.seq > after ? (listedAlert(message, state, nowMs) ?? []) : [],
	);
}

/** The reads of a conversation's messages, the fullest first: with their
 * replies, then its top level only, as a host older than the first serves
 * it. */
const CAUGHT_UP_READS = ["messages", "timeline"] as const;

/** How one catch-up reads what came in a conversation past `after`: by the
 * fullest read the workspace's host serves, from the newest message back,
 * a page at a time, until a page reaches `after` or `CAUGHT_UP_PAGES` were
 * read. A host that refuses a read as not served is asked the next, for
 * the rest of the catch-up too. Anything but a page of messages ends the
 * reading, and is the answer. */
function caughtUpReader(
	ports: Pick<CatchUpPorts, "query">,
	organization: OrganizationId,
) {
	let at = 0;
	const ask = async (conversation: ConversationId, range: TeamRange) => {
		for (;;) {
			const answer = await ports
				.query(organization, {
					read: CAUGHT_UP_READS[at],
					conversation,
					range,
					limit: CAUGHT_UP_PAGE,
				})
				.catch(() => undefined);
			if (at === CAUGHT_UP_READS.length - 1 || !notServed(answer))
				return answer;
			at += 1;
		}
	};
	return async (conversation: ConversationId, after: number) => {
		const messages: TeamMessage[] = [];
		let range: TeamRange = "latest";
		for (let pages = 1; ; pages += 1) {
			const answer = await ask(conversation, range);
			if (!answer || "refused" in answer || answer.answer !== "messages")
				return answer;
			messages.unshift(...answer.messages);
			const lowest = answer.messages[0]?.seq;
			if (
				!answer.more ||
				lowest === undefined ||
				lowest <= after + 1 ||
				pages === CAUGHT_UP_PAGES
			)
				return { ...answer, messages };
			range = { before: lowest };
		}
	};
}

export interface CatchUpPorts {
	state(): TeamClientState;
	subscribe(listener: () => void): () => void;
	query(
		organization: OrganizationId,
		query: TeamQuery,
	): Promise<TeamAnswer | TeamRefused>;
	/** Whether this window sends the app's alerts: only it catches up. */
	sends(): Promise<boolean>;
	/** Whether the person wants team chat alerts now. */
	wanted(): boolean;
	/** This computer's marks of a workspace, if it kept any. */
	stored(organization: OrganizationId): KeptAlertMarks | undefined;
	/** Lets go the marks of the workspaces this computer no longer has. */
	prune(joined: ReadonlySet<OrganizationId>): void;
	/** Team chat was just turned on again: each workspace's first catch-up
	 * only marks, so nothing from before or meanwhile alerts. */
	marksFirst?: boolean;
	notifier: {
		marks(organization: OrganizationId): AlertMarks;
		catchUp(
			organization: OrganizationId,
			alerts: readonly ChatAlertCandidate[],
			rest: UncountedAlerts,
			through: AlertMarks,
			unread: AlertMarks,
		): void;
	};
	now?(): number;
}

/** Catches up each workspace once it is read whole: as the app starts, and
 * again after a watch gap is read again. Returns how it stops. */
export function startChatAlertCatchUp(ports: CatchUpPorts): () => void {
	const now = () => ports.now?.() ?? Date.now();
	/** Caught up since last read whole. */
	const done = new Set<OrganizationId>();
	const running = new Set<OrganizationId>();
	/** Gone stale while a catch-up read: what it found is let go, and the
	 * catch-up after the reread decides. */
	const interrupted = new Set<OrganizationId>();
	const retries = new Map<OrganizationId, ReturnType<typeof setTimeout>>();
	/** Caught up once since this started. */
	const marked = new Set<OrganizationId>();
	let stopped = false;

	/** Catches up the workspace again in a while. */
	const retry = (organization: OrganizationId) => {
		if (stopped || retries.has(organization)) return;
		retries.set(
			organization,
			setTimeout(() => {
				retries.delete(organization);
				done.delete(organization);
				check();
			}, CATCH_UP_RETRY_MS),
		);
	};

	const run = async (organization: OrganizationId) => {
		interrupted.delete(organization);
		const sends = await ports.sends();
		if (stopped || interrupted.has(organization)) return;
		if (!sends) {
			retry(organization);
			return;
		}
		const state = ports.state().workspaces.get(organization);
		if (!state) return;
		const through = newestMarks(state);
		const unread = new Map<ConversationId, number>();
		const stored = ports.stored(organization);
		const found: ChatAlertCandidate[] = [];
		let rest: UncountedAlerts = { messages: 0, conversations: 0 };
		// None kept, or lost: a first run, which only marks. So does the first
		// once team chat is on again.
		const marksOnly = ports.marksFirst === true && !marked.has(organization);
		marked.add(organization);
		if (stored !== undefined && ports.wanted() && !marksOnly) {
			const caughtUp = caughtUpReader(ports, organization);
			const alerted = new Set(
				stored.alerted.map(({ conversation, seq }) =>
					JSON.stringify([conversation, seq]),
				),
			);
			const marks = new Map(stored.marks);
			for (const [conversation, seq] of ports.notifier.marks(organization))
				marks.set(conversation, Math.max(marks.get(conversation) ?? 0, seq));
			const plan = catchUpPlan(state, marks, now());
			rest = plan.rest;
			for (const { conversation, after } of plan.reads) {
				const answer = await caughtUp(conversation, after);
				if (stopped || interrupted.has(organization)) return;
				if (!answer || "refused" in answer || answer.answer !== "messages") {
					// Not read: held here until a catch-up reads it.
					through.set(conversation, after);
					unread.set(conversation, after);
					continue;
				}
				const current = ports.state().workspaces.get(organization) ?? state;
				found.push(
					...caughtUpAlerts(answer.messages, after, current, now()).filter(
						(alert) =>
							!alerted.has(JSON.stringify([alert.conversation, alert.seq])),
					),
				);
			}
		}
		if (stopped || interrupted.has(organization)) return;
		ports.notifier.catchUp(organization, found, rest, through, unread);
		if (unread.size > 0) retry(organization);
		const all = ports.state();
		if (all.read) ports.prune(new Set(all.workspaces.keys()));
	};

	function check() {
		if (stopped) return;
		for (const [organization, state] of ports.state().workspaces) {
			if (state.stale) {
				done.delete(organization);
				if (running.has(organization)) interrupted.add(organization);
			} else if (
				state.listed.size > 0 &&
				!done.has(organization) &&
				!running.has(organization)
			) {
				done.add(organization);
				running.add(organization);
				void run(organization)
					.catch(() => {})
					.finally(() => {
						running.delete(organization);
						check();
					});
			}
		}
	}
	const unsubscribe = ports.subscribe(check);
	check();
	return () => {
		stopped = true;
		unsubscribe();
		for (const timer of retries.values()) clearTimeout(timer);
		retries.clear();
	};
}
