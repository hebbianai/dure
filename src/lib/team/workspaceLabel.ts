import { t } from "@/lib/i18n";
import type { TeamChannelsSnapshot } from "@/lib/team/teamModel";

/** What the view calls a workspace: the person's own by that, any other by
 * its name. One this app has no name for yet is only said to have none: its
 * id would tell a person nothing. */
export function workspaceLabel(
	organization: Pick<
		TeamChannelsSnapshot["organizations"][number],
		"id" | "name" | "personal"
	>,
): string {
	if (organization.personal) return t("team.workspace.personal");
	return organization.name ?? t("team.workspace.unnamed");
}
