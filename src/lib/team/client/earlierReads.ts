// The messages before the first one a conversation holds, as the store reads
// them: a page for each ask, and one read at a time for a conversation.
import type { TeamAnswer, TeamRefused } from "@/lib/team/client/contract";
import type { ConversationId, OrganizationId, TeamOutcome } from "@/lib/team/teamModel";

/** `came` says whether any message did; a refusal says why none could. */
export type EarlierRead = TeamOutcome<{ came: boolean }>;

/** `oldest` gives the number of the first message held; `read` reads the page
 * before it into what is held. Who asks while a read is under way gets its
 * answer, so a page is read once and `came` is said of that read. */
export function createEarlierReads(
	oldest: (organization: OrganizationId, conversation: ConversationId) => number | undefined,
	read: (
		organization: OrganizationId,
		conversation: ConversationId,
		range: { before: number },
	) => Promise<TeamAnswer | TeamRefused>,
) {
	const underWay = new Map<string, Promise<EarlierRead>>();
	return (organization: OrganizationId, conversation: ConversationId): Promise<EarlierRead> => {
		const key = `${organization}\u0000${conversation}`;
		const asked = underWay.get(key);
		if (asked) return asked;
		const before = oldest(organization, conversation);
		if (before === undefined) return Promise.resolve({ taken: true, came: false });
		const reading = read(organization, conversation, { before })
			.then(
				(answer): EarlierRead =>
					"refused" in answer
						? { taken: false, notice: answer.refused }
						: { taken: true, came: (oldest(organization, conversation) ?? before) < before },
			)
			.finally(() => underWay.delete(key));
		underWay.set(key, reading);
		return reading;
	};
}
