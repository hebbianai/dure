// The words that place a principal: whose agent it is.
import { t } from "@/lib/i18n";
import {
	type PrincipalId,
	principalName,
	type TeamChannelsSnapshot,
	type TeamPrincipal,
} from "@/lib/team/teamModel";

/** "Your agent" or "Mina's agent" for an agent; nothing for a person. */
export function teamPrincipalLine(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	principal: TeamPrincipal,
): string | undefined {
	if (principal.kind !== "agent") return undefined;
	return principal.owner === snapshot.viewer
		? t("team.agent.yours")
		: t("team.agent.of", {
				owner: principalName(snapshot.directory, principal.owner),
			});
}

/** Several principals' names in one line, in the reader's language. */
export function principalNames(
	directory: TeamChannelsSnapshot["directory"],
	ids: readonly PrincipalId[],
): string {
	return ids
		.map((id) => principalName(directory, id))
		.join(t("team.list.separator"));
}
