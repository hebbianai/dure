import { t } from "@/lib/i18n";
import type { TeamChannelsSnapshot } from "@/lib/team/teamModel";

/** What the view calls a workspace: the person's own by that, any other by
 * its name, and one whose name the host's hello has not given yet by its id. */
export function workspaceLabel(
	organization: Pick<
		TeamChannelsSnapshot["organizations"][number],
		"id" | "name" | "personal"
	>,
): string {
	if (organization.personal) return t("team.workspace.personal");
	return organization.name ?? organization.id;
}
