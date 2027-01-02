import { useEffect, useState } from "react";
import { clientStorage } from "@/lib/persistence/clientStorage";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import type { OrganizationId } from "@/lib/team/teamModel";

/** Keep the notice for the whole first visit to Workspaces, even when the
 * hub refreshes its list. The caller keys each notice by organization. */
export function useTrialWorkspaceNotice(organization: OrganizationId): boolean {
	const key = `dure.team.trialNotice.v1:${frontendAppChannel()}:${organization}`;
	const [show] = useState(() => {
		try {
			return clientStorage.getItem(key) !== "1";
		} catch {
			return true;
		}
	});
	useEffect(() => {
		if (!show) return;
		try {
			clientStorage.setItem(key, "1");
		} catch {
			// If storage is unavailable, the next visit may show it again.
		}
	}, [key, show]);
	return show;
}
