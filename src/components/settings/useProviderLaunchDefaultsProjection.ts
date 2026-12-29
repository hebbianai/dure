import { useBackendLaunchDefaults } from "@/lib/settings/backendLaunchFeatures";
import { useStore } from "@/store";
import type { Provider } from "@/types";
import { useEffect } from "react";
import { installProviderLaunchDefaultsProjection } from "@/lib/settings/providerLaunchDefaults";

export function useProviderLaunchDefaultsProjection() {
	useEffect(() => installProviderLaunchDefaultsProjection(), []);
}

/** Only show defaults from the computer that will start the agent. */
export function useLaunchPermissions(profileId = "local", provider?: string) {
	const remote = useBackendLaunchDefaults(profileId === "local" ? undefined : profileId);
	const here = useStore((state) => state.providerLaunchDefaultsProfileId === profileId);
	const localSupport = useStore((state) => state.providerLaunchDefaultsBackend?.commandApproval);
	const localBypass = useStore((state) => provider && state.skipPermissions[provider as Provider]);
	const defaults = remote?.projection;
	return {
		supported: Boolean(here ? localSupport : defaults?.backend.commandApproval),
		inheritsBypass: Boolean(here ? localBypass :
			provider && defaults?.document.defaults[provider]?.permissionMode === "bypass_approvals"),
	};
}
