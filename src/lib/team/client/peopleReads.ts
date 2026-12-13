// Who is in an organization, as the store reads it: an older answer never
// replaces a newer one, and a change is asked about until it is answered.
import type { TeamAnswer, TeamRefused } from "@/lib/team/client/contract";
import { type Retries, retries } from "@/lib/team/client/pacing";
import { type AskHost, unread } from "@/lib/team/client/reads";
import type { OrganizationId } from "@/lib/team/teamModel";

interface Reading {
	/** How many reads began, and the newest whose answer was taken: counted
	 * on for a workspace left and joined anew, so that an answer from before
	 * is older there too. */
	began: number;
	taken: number;
	/** Who is in changed since the last read for a change was asked. */
	due: boolean;
	/** Reads for a change are under way, one at a time. */
	busy: boolean;
	/** Whether a change is still to be asked about, as the newest one said. */
	still: () => boolean;
	tries: Retries;
}

export function createPeopleReads(askHost: AskHost, retryMs: number) {
	const readings = new Map<OrganizationId, Reading>();
	const readingOf = (organization: OrganizationId) => {
		let reading = readings.get(organization);
		if (!reading) {
			reading = { began: 0, taken: 0, due: false, busy: false, still: () => false, tries: retries(retryMs) };
			readings.set(organization, reading);
		}
		return reading;
	};
	const read = async (organization: OrganizationId): Promise<TeamAnswer | TeamRefused> => {
		const reading = readingOf(organization);
		reading.began += 1;
		const mine = reading.began;
		const { answer, take } = await askHost(organization, { read: "people" }, { read: "people" });
		if ("refused" in answer) take(answer);
		else if (mine > reading.taken) {
			reading.taken = mine;
			take(answer);
		}
		return answer;
	};
	return {
		read,
		/** Who is in changed, and nothing will tell of it again: read once
		 * more for however many changes came meanwhile, and tried again while
		 * the host is away or busy, as long as `still` holds. */
		async changed(organization: OrganizationId, still: () => boolean) {
			const reading = readingOf(organization);
			reading.due = true;
			reading.still = still;
			// Told of it, the host is there: a read that waits for it goes now.
			reading.tries.wake();
			if (reading.busy) return;
			reading.busy = true;
			try {
				while (reading.due && reading.still()) {
					reading.due = false;
					const answer = await read(organization);
					if (unread(answer)) {
						reading.due = true;
						await reading.tries.wait(answer.refused.retryAfterMs);
					}
				}
			} finally {
				reading.busy = false;
			}
		},
	};
}
