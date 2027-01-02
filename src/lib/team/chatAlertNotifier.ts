// Team chat alerts as system notifications (#1631): what the rule finds in
// each applied watch batch (`chatAlerts.ts`), held until its author is named
// and gathered for a moment, then sent once through the app's one
// notification owner, unless the person is looking at it. What it reads and
// where it sends are ports, so it holds no store, window or IPC itself.
import {
	type ChatAlert,
	type ChatAlertCandidate,
	type ChatAlertNotice,
	type ChatMessagePlace,
	type UncountedAlerts,
	chatAlertCandidates,
	listedAlert,
	messageChangedIn,
	shownNotices,
	unlistedMessages,
	waitingAlertAfter,
	waitingMessageAfter,
} from "@/lib/team/chatAlerts";
import {
	type AlertMarks,
	createJudgedMarks,
	type MessagePlace,
} from "@/lib/team/chatAlertMarks";
import type { AppliedWatch } from "@/lib/team/client/teamClientStore";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type {
	OrganizationId,
	PrincipalId,
	TeamMessage,
} from "@/lib/team/teamModel";

export interface ChatAlertPorts {
	/** Whether the person wants team chat alerts now. */
	wanted(): boolean;
	/** Whether a window shows the person this message now, and so no alert
	 * is wanted for it. */
	inView(place: ChatMessagePlace): boolean;
	/** Whether this window is the one that sends the app's alerts. */
	sends(): Promise<boolean>;
	notify(notice: ChatAlertNotice): Promise<unknown>;
	/** Takes delivered notifications back, by their event ids. */
	withdraw?(eventIds: readonly string[]): void;
	/** The name the membership log this app followed gives the author, or
	 * nothing while it does not name them. */
	sender(organization: OrganizationId, author: PrincipalId): string | undefined;
	/** Reads who is in the organization again. */
	readPeople(organization: OrganizationId): void;
	/** What this app holds of the organization now: a message that came
	 * before its conversation was listed is judged once it is. */
	workspace(organization: OrganizationId): WorkspaceState | undefined;
	/** Keeps this computer's marks of a workspace, and the messages that
	 * alerted above them (`chatAlertMarks.ts`): only the window that sends
	 * the app's alerts keeps them. */
	keep?(
		organization: OrganizationId,
		kept: { marks?: AlertMarks; alerted?: readonly MessagePlace[] },
	): void;
	now?(): number;
}

/** Alerts are gathered until none came for this long, so a burst that
 * arrives over a moment goes out as one summary: what came while the app
 * was away can reach it in pieces a second or more apart... */
export const GATHER_MS = 2_000;
/** ...but no longer than this from the first: a steady stream still alerts. */
export const MAX_GATHER_MS = 6_000;
/** How long an alert waits for its author's name before it is let go: an
 * id is never shown in its place. */
export const NAME_WAIT_MS = 10_000;
/** How many delivered notifications it remembers, to withdraw one. */
const DELIVERED_KEPT = 200;
/** How many messages it remembers having taken in. */
const TAKEN_KEPT = 1_000;

export function createChatAlertNotifier(
	ports: ChatAlertPorts,
	{
		gatherMs = GATHER_MS,
		maxGatherMs = MAX_GATHER_MS,
		nameWaitMs = NAME_WAIT_MS,
	} = {},
) {
	const now = () => ports.now?.() ?? Date.now();
	/** Messages whose conversation was not listed yet when they came. */
	let unlisted: {
		organization: OrganizationId;
		message: TeamMessage;
		until: number;
	}[] = [];
	let unnamed: { candidate: ChatAlertCandidate; until: number }[] = [];
	let named: ChatAlert[] = [];
	/** Alerts on their way out, while the window is asked whether it sends
	 * them: a batch meanwhile still takes one back. */
	const leaving = new Set<{ alerts: ChatAlert[] }>();
	/** The messages taken in lately, by place: one the watch tells again,
	 * while it waits or once it went, is not taken twice. */
	const taken = new Set<string>();
	/** Through which message each conversation's alerts were decided here. */
	const judged = createJudgedMarks();
	/** The workspaces caught up since they were last read whole: only
	 * there do the marks move, and are they kept. Before, and while a gap
	 * is read again, the catch-up decides what came. */
	const caughtUp = new Set<OrganizationId>();
	/** Whether this window was last found to send the app's alerts: only
	 * then does it keep the marks. */
	let alerting = false;
	/** The notifications it delivered lately, and the message whose text
	 * each shows: one is withdrawn once its message changes. */
	let delivered: {
		eventId: string;
		organization: OrganizationId;
		conversation: string;
		seq: number;
	}[] = [];
	/** A catch-up's alerts, by place: they go out as one. */
	const together = new Set<string>();
	/** What the catch-up counted where it did not read. */
	const togetherRests = new Map<OrganizationId, UncountedAlerts>();
	/** The authors whose names were asked for while their alerts wait, so
	 * each one is asked for once and a new one is asked for again. */
	const asked = new Set<string>();
	let gathering: ReturnType<typeof setTimeout> | undefined;
	/** When the alerts gathered now began, and how many the wait is for. */
	let gatheredSince: number | undefined;
	let gatheredCount = 0;
	let expiring: ReturnType<typeof setTimeout> | undefined;
	let stopped = false;

	const placeKey = (
		organization: OrganizationId,
		{ conversation, seq }: Pick<ChatAlertCandidate, "conversation" | "seq">,
	) => JSON.stringify([organization, conversation, seq]);
	const inTogether = (alert: ChatAlert) =>
		together.has(placeKey(alert.organization, alert));

	/** Whether this message is new here; it is then remembered. */
	const take = (
		organization: OrganizationId,
		place: Pick<ChatAlertCandidate, "conversation" | "seq">,
	) => {
		const key = placeKey(organization, place);
		if (taken.has(key)) return false;
		taken.add(key);
		const [oldest] = taken;
		if (taken.size > TAKEN_KEPT && oldest !== undefined) taken.delete(oldest);
		return true;
	};

	/** What of a workspace still waits to be decided. */
	const waitingOf = (organization: OrganizationId) => [
		...unlisted
			.filter((entry) => entry.organization === organization)
			.map((entry) => entry.message),
		...[
			...unnamed.map((entry) => entry.candidate),
			...named,
			...[...leaving].flatMap((each) => each.alerts),
		].filter((alert) => alert.organization === organization),
	];

	/** Whether a message of `organization` already waits here. */
	const waits = (
		organization: OrganizationId,
		{ conversation, seq }: Pick<ChatAlertCandidate, "conversation" | "seq">,
	) =>
		waitingOf(organization).some(
			(waiting) => waiting.conversation === conversation && waiting.seq === seq,
		);
	/** New here: neither taken lately nor still waiting. */
	const fresh = (
		organization: OrganizationId,
		place: Pick<ChatAlertCandidate, "conversation" | "seq">,
	) => take(organization, place) && !waits(organization, place);

	/** Lets go what waits, of one workspace or of all. */
	const forget = (organization?: OrganizationId) => {
		const kept = (of: OrganizationId) =>
			organization !== undefined && of !== organization;
		unlisted = unlisted.filter((entry) => kept(entry.organization));
		unnamed = unnamed.filter((entry) => kept(entry.candidate.organization));
		named = named.filter((alert) => kept(alert.organization));
		gatheredCount = Math.min(gatheredCount, named.length);
		if (named.length === 0) {
			clearTimeout(gathering);
			gathering = undefined;
			gatheredSince = undefined;
		}
		for (const each of leaving)
			each.alerts = each.alerts.filter((alert) => kept(alert.organization));
		// An author asked for again comes again: the people are read anew.
		for (const key of asked)
			if (!kept(key.slice(0, key.indexOf("\u0000")))) asked.delete(key);
		for (const key of together)
			if (!kept(JSON.parse(key)[0])) together.delete(key);
		for (const of of togetherRests.keys())
			if (!kept(of)) togetherRests.delete(of);
	};

	const keep = (
		organization: OrganizationId,
		alerted: readonly MessagePlace[] = [],
	) => {
		if (!alerting) return;
		if (caughtUp.has(organization))
			ports.keep?.(organization, {
				marks: judged.marks(organization, waitingOf(organization)),
				alerted,
			});
		else if (alerted.length > 0) ports.keep?.(organization, { alerted });
	};

	/** What the catch-ups of these alerts' workspaces counted past what
	 * they read. */
	const restOf = (alerts: readonly ChatAlert[]): UncountedAlerts => {
		let messages = 0;
		let conversations = 0;
		for (const organization of new Set(
			alerts.map((alert) => alert.organization),
		)) {
			const rest = togetherRests.get(organization);
			messages += rest?.messages ?? 0;
			conversations += rest?.conversations ?? 0;
		}
		return { messages, conversations };
	};

	/** Live alerts each, as they came; a catch-up's as one. */
	const notify = (alerts: readonly ChatAlert[]) => {
		const caught = alerts.filter(inTogether);
		const notices = [
			...shownNotices(alerts.filter((alert) => !inTogether(alert))),
			...shownNotices(caught, { together: true, rest: restOf(caught) }),
		];
		for (const { notice, shows } of notices) {
			void ports.notify(notice).catch(() => {});
			if (shows) delivered.push({ eventId: notice.eventId, ...shows });
		}
		delivered = delivered.slice(-DELIVERED_KEPT);
	};

	const isReadInWorkspace = ({
		organization,
		conversation,
		seq,
	}: {
		organization: OrganizationId;
		conversation: string;
		seq: number;
	}) => {
		const listed = ports.workspace(organization)?.listed.get(conversation);
		return listed !== undefined && listed.lastReadSeq >= seq;
	};

	const dropTogether = (
		dropped: readonly {
			readonly organization: OrganizationId;
			readonly conversation: string;
			readonly seq: number;
		}[],
	) => {
		if (dropped.length === 0) return;
		const touchedOrgs = new Set<OrganizationId>();
		for (const alert of dropped) {
			const key = placeKey(alert.organization, alert);
			if (together.delete(key)) touchedOrgs.add(alert.organization);
		}
		for (const org of touchedOrgs) {
			let remaining = false;
			for (const key of together) {
				if (JSON.parse(key)[0] === org) {
					remaining = true;
					break;
				}
			}
			if (!remaining) togetherRests.delete(org);
		}
	};

	const withdrawRead = () => {
		const read = delivered.filter(isReadInWorkspace);
		if (read.length > 0) {
			delivered = delivered.filter((each) => !read.includes(each));
			ports.withdraw?.(read.map((each) => each.eventId));
		}
		const droppedWaiting: {
			organization: OrganizationId;
			conversation: string;
			seq: number;
		}[] = [];
		unnamed = unnamed.filter((entry) => {
			if (!isReadInWorkspace(entry.candidate)) return true;
			droppedWaiting.push(entry.candidate);
			return false;
		});
		named = named.filter((alert) => {
			if (!isReadInWorkspace(alert)) return true;
			droppedWaiting.push(alert);
			return false;
		});
		gatheredCount = Math.min(gatheredCount, named.length);
		if (named.length === 0) {
			clearTimeout(gathering);
			gathering = undefined;
			gatheredSince = undefined;
		}
		for (const each of leaving) {
			each.alerts = each.alerts.filter((alert) => {
				if (!isReadInWorkspace(alert)) return true;
				droppedWaiting.push(alert);
				return false;
			});
		}
		dropTogether(droppedWaiting);
	};

	const send = async () => {
		gathering = undefined;
		gatheredSince = undefined;
		gatheredCount = 0;
		const due = named;
		named = [];
		const wanted = !stopped && ports.wanted();
		// Looked at or already read meanwhile: no alert.
		const going = {
			alerts: wanted
				? due.filter(
						(alert) => !ports.inView(alert) && !isReadInWorkspace(alert),
					)
				: [],
		};
		const hadTogether = due.filter(inTogether);
		if (going.alerts.length > 0) {
			leaving.add(going);
			try {
				alerting = await ports.sends();
			} catch {
				// Not known to send: as a window that does not.
				alerting = false;
			} finally {
				leaving.delete(going);
			}
			if (alerting && !stopped) notify(going.alerts);
		}
		for (const alert of due)
			together.delete(placeKey(alert.organization, alert));
		for (const alert of hadTogether) togetherRests.delete(alert.organization);
		if (stopped) return;
		const sent = alerting ? going.alerts : [];
		for (const organization of new Set(due.map((alert) => alert.organization)))
			keep(
				organization,
				sent
					.filter((alert) => alert.organization === organization)
					.map(({ conversation, seq }) => ({ conversation, seq })),
			);
	};

	/** Judges what its conversation's listing lets it, names what it can;
	 * lets go what waited too long. */
	const settle = () => {
		const at = now();
		const unjudged: typeof unlisted = [];
		for (const entry of unlisted) {
			const state = ports.workspace(entry.organization);
			if (state?.listed.has(entry.message.conversation)) {
				const candidate = listedAlert(entry.message, state, at);
				if (candidate && !ports.inView(candidate))
					unnamed.push({ candidate, until: entry.until });
			} else if (at < entry.until) unjudged.push(entry);
		}
		unlisted = unjudged;
		const waiting: typeof unnamed = [];
		for (const entry of unnamed) {
			const sender = ports.sender(
				entry.candidate.organization,
				entry.candidate.author,
			);
			if (sender !== undefined) named.push({ ...entry.candidate, sender });
			else if (at < entry.until) waiting.push(entry);
		}
		unnamed = waiting;
		clearTimeout(expiring);
		expiring = undefined;
		const author = ({ candidate }: (typeof waiting)[number]) =>
			`${candidate.organization}\u0000${candidate.author}`;
		const waitingFor = new Set(waiting.map(author));
		for (const key of asked) if (!waitingFor.has(key)) asked.delete(key);
		const reads = new Set<OrganizationId>();
		for (const entry of waiting) {
			if (asked.has(author(entry))) continue;
			asked.add(author(entry));
			reads.add(entry.candidate.organization);
		}
		for (const organization of reads) ports.readPeople(organization);
		const untils = [...unlisted, ...waiting].map((entry) => entry.until);
		if (untils.length > 0)
			expiring = setTimeout(settle, Math.max(0, Math.min(...untils) - at));
		// Each newly named alert waits for the burst it may be part of.
		if (named.length > gatheredCount) {
			gatheredSince ??= at;
			gatheredCount = named.length;
			clearTimeout(gathering);
			const wait = Math.min(gatherMs, gatheredSince + maxGatherMs - at);
			gathering = setTimeout(() => void send(), Math.max(0, wait));
		}
	};

	return {
		/** What one applied batch brings. */
		observe(batch: AppliedWatch) {
			if (stopped) return;
			const organization = batch.after.workspace.id;
			// A gap passed something over, a deletion maybe: what waits of
			// its workspace goes, as what the gap passed over does, and the
			// catch-up after it reads that again.
			if (batch.watched.gap) {
				for (const place of waitingOf(organization)) {
					judged.undecided(organization, place.conversation, place.seq);
					// Taken in again when the catch-up reads it.
					taken.delete(placeKey(organization, place));
				}
				forget(organization);
				caughtUp.delete(organization);
				return;
			}
			// A notification whose message was deleted, taken down, purged or
			// edited since goes: what it shows is no longer what was written.
			const changed = delivered.filter(
				(each) =>
					each.organization === organization &&
					messageChangedIn(each, batch.watched),
			);
			if (changed.length > 0) {
				delivered = delivered.filter((each) => !changed.includes(each));
				ports.withdraw?.(changed.map((each) => each.eventId));
			}
			withdrawRead();
			// What it brings is decided here, whether it alerts or not. While
			// the workspace is read again after a gap, the catch-up decides.
			if (caughtUp.has(organization) && !batch.after.stale)
				for (const event of batch.watched.events)
					if (event.event === "posted")
						judged.judged(
							organization,
							event.message.conversation,
							event.message.seq,
						);
			// Not wanted now: what waits goes too, so that nothing missed
			// meanwhile, a deletion say, goes out once they are wanted again.
			if (!ports.wanted()) {
				forget();
				keep(organization);
				return;
			}
			const at = now();
			// What still waits goes out as the batch leaves its message, or
			// not at all: deleted, taken down or edited away meanwhile.
			const later = <Alert extends ChatAlertCandidate>(alert: Alert) =>
				waitingAlertAfter(alert, batch.watched, batch.after, at);
			unnamed = unnamed.flatMap((entry) => {
				const candidate = later(entry.candidate);
				return candidate ? [{ ...entry, candidate }] : [];
			});
			named = named.flatMap((alert) => later(alert) ?? []);
			gatheredCount = Math.min(gatheredCount, named.length);
			for (const each of leaving)
				each.alerts = each.alerts.flatMap((alert) => later(alert) ?? []);
			unlisted = unlisted.flatMap((entry) => {
				const message = waitingMessageAfter(
					entry.message,
					entry.organization,
					batch.watched,
					batch.after,
				);
				return message ? [{ ...entry, message }] : [];
			});
			for (const message of unlistedMessages(batch.watched, batch.after))
				if (fresh(organization, message))
					unlisted.push({ organization, message, until: at + nameWaitMs });
			for (const candidate of chatAlertCandidates(
				batch.before,
				batch.watched,
				batch.after,
				at,
			)) {
				if (fresh(organization, candidate) && !ports.inView(candidate))
					unnamed.push({ candidate, until: at + nameWaitMs });
			}
			if (unnamed.length > 0 || unlisted.length > 0) settle();
			keep(organization);
		},
		/** A catch-up's alerts, found by the window that sends the app's
		 * alerts: they go out as one notification at most, which also counts
		 * `rest`. Each conversation is decided through `through`, except
		 * those it could not read (`unread`), held where it read from. */
		catchUp(
			organization: OrganizationId,
			alerts: readonly ChatAlertCandidate[],
			rest: UncountedAlerts,
			through: AlertMarks,
			unread: AlertMarks = new Map(),
		) {
			if (stopped) return;
			alerting = true;
			caughtUp.add(organization);
			judged.hold(organization, unread);
			for (const [conversation, seq] of through)
				judged.judged(organization, conversation, seq);
			const at = now();
			let added = 0;
			if (ports.wanted())
				for (const candidate of alerts) {
					if (!fresh(organization, candidate) || ports.inView(candidate))
						continue;
					unnamed.push({ candidate, until: at + nameWaitMs });
					together.add(placeKey(organization, candidate));
					added += 1;
				}
			// What the list counted is this catch-up's alone.
			if (added > 0) togetherRests.set(organization, rest);
			keep(organization);
			if (unnamed.length > 0) settle();
		},
		/** This window's marks of a workspace, as it keeps them. */
		marks(organization: OrganizationId): AlertMarks {
			return judged.marks(organization, waitingOf(organization));
		},
		/** What the store holds changed: a name may be known now, a
		 * conversation listed, or a read mark raised. */
		recheck() {
			if (stopped) return;
			withdrawRead();
			if (unnamed.length > 0 || unlisted.length > 0) settle();
		},
		stop() {
			stopped = true;
			clearTimeout(gathering);
			clearTimeout(expiring);
			forget();
			delivered = [];
		},
	};
}
