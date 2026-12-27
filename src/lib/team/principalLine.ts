// The words that place a principal: whose agent it is.
import { t } from "@/lib/i18n";
import {
	type PrincipalId,
	principalName,
	type TeamChannelsSnapshot,
	type TeamPrincipal,
} from "@/lib/team/teamModel";

/** A name as a sentence says it: "Someone" until it is known. */
export const nameInWords = (name: string | undefined): string => name ?? t("team.someone");

/** "Your agent" or "Mina's agent" for an agent; nothing for a person, nor
 * for an agent in the person's personal workspace (#2651), where every
 * agent is theirs. */
export function teamPrincipalLine(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	principal: TeamPrincipal,
	organization?: { personal?: boolean },
): string | undefined {
	if (principal.kind !== "agent") return undefined;
	if (principal.owner === snapshot.viewer && organization?.personal) return undefined;
	return principal.owner === snapshot.viewer
		? t("team.agent.yours")
		: t("team.agent.of", {
				owner: nameInWords(principalName(snapshot.directory, principal.owner)),
			});
}

/** Several principals' names in one line, in the reader's language. */
export function principalNames(
	directory: TeamChannelsSnapshot["directory"],
	ids: readonly PrincipalId[],
): string {
	return ids
		.map((id) => nameInWords(principalName(directory, id)))
		.join(t("team.list.separator"));
}

/** How many tints a person's avatar may wear: the source graph's lane hues,
 * so no new palette is drawn for people. */
const AVATAR_TINTS = 10;

/** The tint a person keeps everywhere, from their id alone. */
export function avatarTint(id: PrincipalId): number {
	// FNV-1a, then mixed, so ids that differ in one character still spread.
	let hash = 0x811c9dc5;
	for (const char of id) {
		hash ^= char.codePointAt(0) ?? 0;
		hash = Math.imul(hash, 0x01000193);
	}
	hash ^= hash >>> 16;
	hash = Math.imul(hash, 0x45d9f3b);
	hash ^= hash >>> 16;
	return (hash >>> 0) % AVATAR_TINTS;
}
