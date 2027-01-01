import { useCallback, useState } from "react";
import { BackendSignInDialog, type BackendSignInDialogTarget } from "./BackendSignInDialog";
import { useSignInDialog } from "./useSignInDialog";
import type { LaunchCatalog } from "@/lib/agents/launchCatalogs";
import { catalogAllowsSignIn } from "@/lib/agents/providerModels";
import { providerCatalogSignIn } from "@/lib/agents/providerSignIn";

/** A login action belongs to the group that asked for it. Closing the
 * model menu must not move sign-in to the currently selected service. */
export function useLaunchCatalogSignIn(entries: readonly LaunchCatalog[], server: string, refresh: () => void) {
	const local = useSignInDialog();
	const [target, setTarget] = useState<BackendSignInDialogTarget>();
	const action = useCallback((entry: LaunchCatalog) => {
		const { provider, failure, read: { login } } = entry;
		const remote = login.routeAuthority.target.source === "ssh";
		if (!catalogAllowsSignIn(provider, failure, remote)) return;
		if (!remote) return () => {
			void local.open(providerCatalogSignIn(provider, login.referenceId ?? undefined, refresh));
		};
		return () => setTarget({
			profileId: login.routeAuthority.profileId, provider, server,
			accounts: entries.flatMap((item) => item.provider === provider && item.read.login.referenceId
				? [{ id: item.read.login.referenceId, name: item.accountName }] : []),
		});
	}, [entries, local.open, refresh, server]);
	return {
		action,
		dialog: target
			? <BackendSignInDialog target={target} onClose={() => setTarget(undefined)} onSignedIn={refresh} />
			: local.dialog,
	};
}
