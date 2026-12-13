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
	chatAlertCandidates,
	chatAlertNotices,
	listedAlert,
	unlistedMessages,
	waitingAlertAfter,
	waitingMessageAfter,
} from "@/lib/team/chatAlerts";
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
	/** The name the membership log this app followed gives the author, or
	 * nothing while it does not name them. */
	sender(organization: OrganizationId, author: PrincipalId): string | undefined;
	/** Reads who is in the organization again. */
	readPeople(organization: OrganizationId): void;
	/** What this app holds of the organization now: a message that came
	 * before its conversation was listed is judged once it is. */
	workspace(organization: OrganizationId): WorkspaceState | undefined;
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
	/** The authors whose names were asked for while their alerts wait, so
	 * each one is asked for once and a new one is asked for again. */
	const asked = new Set<string>();
	let gathering: ReturnType<typeof setTimeout> | undefined;
	/** When the alerts gathered now began, and how many the wait is for. */
	let gatheredSince: number | undefined;
	let gatheredCount = 0;
	let expiring: ReturnType<typeof setTimeout> | undefined;
	let stopped = false;

	const send = async () => {
		gathering = undefined;
		gatheredSince = undefined;
		gatheredCount = 0;
		const due = named;
		named = [];
		if (stopped || !ports.wanted()) return;
		// Looked at meanwhile: no alert.
		const unseen = due.filter((alert) => !ports.inView(alert));
		if (unseen.length === 0 || !(await ports.sends()) || stopped) return;
		for (const notice of chatAlertNotices(unseen))
			void ports.notify(notice).catch(() => {});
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
			if (stopped || !ports.wanted()) return;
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
				unlisted.push({
					organization: batch.after.workspace.id,
					message,
					until: at + nameWaitMs,
				});
			for (const candidate of chatAlertCandidates(
				batch.before,
				batch.watched,
				batch.after,
				at,
			)) {
				if (!ports.inView(candidate))
					unnamed.push({ candidate, until: at + nameWaitMs });
			}
			if (unnamed.length > 0 || unlisted.length > 0) settle();
		},
		/** What the store holds changed: a name may be known now, or a
		 * conversation listed. */
		recheck() {
			if (!stopped && (unnamed.length > 0 || unlisted.length > 0)) settle();
		},
		stop() {
			stopped = true;
			clearTimeout(gathering);
			clearTimeout(expiring);
			unlisted = [];
			unnamed = [];
			named = [];
		},
	};
}
