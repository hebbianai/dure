import type { OrganizationId, TeamMessage } from "@/lib/team/teamModel";

const PREFIX = "question-";

/** One owner's press across windows and retries. A revised question needs
 * its own review. No personal agent id leaves Work. */
export function questionPostId(
	channel: { organization: OrganizationId },
	question: Pick<TeamMessage, "seq" | "editedAtMs">,
): string {
	return `${PREFIX}${channel.organization}-${question.seq}-${question.editedAtMs ?? 0}`;
}

export function isQuestionPostId(clientId: string): boolean {
	return clientId.startsWith(PREFIX) && /^.+-\d+-\d+$/.test(clientId.slice(PREFIX.length));
}
