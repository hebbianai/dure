import { useOptionalTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { usePersonalSpace, useTeamSpace } from "@/components/team/TeamSpaceRoot";

/** The personal switch shares Workspaces when that page exists, even if team chat is off. */
export function useWorkspaceSettings() {
	const flows = useOptionalTeamFlows();
	const offered = useTeamSpace()?.offered;
	const personal = usePersonalSpace();
	const team = Boolean(flows || offered);
	const personalPage = !personal?.offered ? undefined : team ? "workspaces" : "appearance";
	return { team, personal, personalPage } as const;
}
