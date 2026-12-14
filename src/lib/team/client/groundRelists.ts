import type { OrganizationId } from "@/lib/team/teamModel";

/** How soon the list is read again while direct conversations wait to be
 * read and the last read left no fewer of them. */
export const RELIST_MS = 20_000;

/** How long a conversation the person opened may take to be told of by the
 * watch before the list is read for it: one Dure did not show (D0 8.3) is
 * named again by the host, and told of by nothing new. */
export const OPENED_MS = 2_000;

/** When to read a workspace's list again while it holds direct conversations
 * without a ground that a list read left for a later one (D0 8.3): at once
 * while each read leaves fewer, and otherwise after `waitMs`, also past a
 * read that was refused. A host that answers none of them is asked at that
 * pace, and no faster. */
export function createRelists(list: (organization: OrganizationId) => void, waitMs: number, openedMs = OPENED_MS) {
	const timers = new Map<OrganizationId, ReturnType<typeof setTimeout>>();
	const openings = new Set<ReturnType<typeof setTimeout>>();
	/** How many the last list read that was answered left. */
	const left = new Map<OrganizationId, number>();
	const later = (organization: OrganizationId) => {
		clearTimeout(timers.get(organization));
		timers.delete(organization);
	};
	return {
		/** After a list read that left `now` of them, or undefined for a read
		 * that was refused. Says whether to read the list again at once. */
		after(organization: OrganizationId, now: number | undefined): boolean {
			later(organization);
			const before = left.get(organization) ?? 0;
			if (now !== undefined) left.set(organization, now);
			if ((now ?? before) === 0) return false;
			if (now !== undefined && (before === 0 || now < before)) return true;
			timers.set(
				organization,
				setTimeout(() => {
					timers.delete(organization);
					list(organization);
				}, waitMs),
			);
			return false;
		},
		/** After the person opened a conversation: the list is read for it
		 * if it is not `listed` by then. */
		opened(organization: OrganizationId, listed: () => boolean) {
			const opening = setTimeout(() => {
				openings.delete(opening);
				if (!listed()) list(organization);
			}, openedMs);
			openings.add(opening);
		},
		stop() {
			for (const organization of [...timers.keys()]) later(organization);
			for (const opening of openings) clearTimeout(opening);
			openings.clear();
			left.clear();
		},
	};
}
