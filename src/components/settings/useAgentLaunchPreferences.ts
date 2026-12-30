import { isActiveProvider } from "@/lib/agents/providerCatalog";
import { useState } from "react";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import {
	synchronizeProviderLaunchDefaults,
	updateProviderLaunchFeature,
	updateProviderLaunchPermissionDefault,
} from "@/lib/settings/providerLaunchDefaults";
import { providerLaunchFeatureRows } from "@/lib/settings/providerLaunchFeatures";
import { useOfferedLaunchFeatures } from "@/lib/settings/useOfferedLaunchFeatures";
import { useStore } from "@/store";
import type { Provider } from "@/types";

/** One write of the backend's launch defaults at a time from a control. */
function useLaunchDefaultsWrite() {
	const [updating, setUpdating] = useState(false);
	const runUpdate = (request: Promise<void>) => {
		setUpdating(true);
		void request.catch(() => {}).finally(() => setUpdating(false));
	};
	return { updating, runUpdate };
}

export function useAgentLaunchPreferences() {
	const availableProviders = useAvailableProviders();
	const defaultProvider = useStore((state) => state.uiPrefs.defaultProvider);
	const moved = useStore((state) => state.defaultProviderUpgrade === "moved");
	const setUi = useStore((state) => state.setUiPrefs);
	const skipPermissions = useStore((state) => state.skipPermissions);
	const permissionsReady = useStore(
		(state) => state.providerLaunchDefaults !== null,
	);
	const providerDefaultsError = useStore(
		(state) => state.providerLaunchDefaultsError,
	);
	const { updating, runUpdate } = useLaunchDefaultsWrite();
	return {
		availableProviders,
		defaultProvider: defaultProvider && isActiveProvider(defaultProvider) ? defaultProvider : undefined,
		moved,
		dismissUpgrade: () => useStore.setState({ defaultProviderUpgrade: undefined }),
		skipPermissions,
		permissionsReady,
		providerDefaultsError,
		updating,
		setDefaultProvider: (value: "auto" | Provider) =>
			setUi({ defaultProvider: value === "auto" ? undefined : value }),
		retryPermissions: () => runUpdate(synchronizeProviderLaunchDefaults()),
		updatePermissions: (provider: Provider | readonly Provider[], value: boolean) =>
			runUpdate(updateProviderLaunchPermissionDefault(provider, value)),
	};
}

/** The launch features this app offers, as this computer's backend has
 * them. */
export function useProviderLaunchFeatures() {
	const offered = useOfferedLaunchFeatures();
	const document = useStore((state) => state.providerLaunchDefaults);
	const { updating, runUpdate } = useLaunchDefaultsWrite();
	return {
		rows: providerLaunchFeatureRows(offered, document),
		updating,
		updateFeature: (provider: Provider, feature: string, enabled: boolean) =>
			runUpdate(updateProviderLaunchFeature(provider, feature, enabled)),
	};
}
