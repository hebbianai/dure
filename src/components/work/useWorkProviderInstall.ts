import { useContext } from "react";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { refreshInstalledProviders } from "@/lib/agents/agentInstalls";
import type { ProviderInstallCommand } from "@/lib/agents/providerInstallCommand";
import {
	openProviderInstall,
	providerInstallBeside,
} from "@/lib/agents/providerInstallPane";
import type { SshHostConfig } from "@/types";

/** Runs a provider CLI installer beside Work (when Work owns a sign-in place)
 * or in a Space command pane, refreshing local installed provider state on
 * completion. */
export function useWorkProviderInstall(activeSpaceId: string) {
	const place = useContext(WorkSignInPlace);
	return (
		entry: ProviderInstallCommand,
		options?: {
			host?: SshHostConfig;
			onComplete?: () => void;
		},
	) => {
		const host = options?.host;
		if (!place) {
			openProviderInstall(entry, activeSpaceId, host);
			return;
		}
		void place({
			...providerInstallBeside(entry, host),
			// On this computer it ends by itself, so it may finish out of sight.
			finishesAlone: !host,
			onSignedIn: () => {
				if (!host) void refreshInstalledProviders();
				options?.onComplete?.();
			},
		});
	};
}
