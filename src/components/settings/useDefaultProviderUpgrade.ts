import { useEffect, useMemo } from "react";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import { useBackendLoginRegistries } from "@/lib/agents/backendLoginRegistry";
import { upgradedDefaultProvider } from "@/lib/agents/defaultProviderUpgrade";
import { accountProviders } from "@/lib/agents/providers";
import { appHomeInfo } from "@/lib/ipc/hmux";
import { accountLoginIdentity } from "@/lib/ipc/system";
import { useStore } from "@/store";

/** Only on upgrades, in the main window. Wait for delayed registries and
 * never let their answer replace a choice made while the read was out. */
export function useDefaultProviderUpgrade(main: boolean) {
	const pending = useStore((state) => main && state.defaultProviderUpgrade === "pending");
	const available = useAvailableProviders();
	const installed = useStore((state) => state.installedAgentsDetected ? state.installedAgents : undefined);
	const accounts = useStore((state) => state.accounts);
	const providers = useMemo(() => pending ? accountProviders() : [], [pending]);
	const { registries, loading, failed } = useBackendLoginRegistries("local", providers, { open: pending, observe: false });
	useEffect(() => {
		if (!pending || !installed || !providers.length || loading.size) return;
		let current = true;
		void appHomeInfo().then(({ appRoot }) => upgradedDefaultProvider(
			providers, available, registries, accounts, `${appRoot}/accounts`, accountLoginIdentity, installed, failed,
		)).then((choice) => {
			if (!current || choice === "pending") return;
			useStore.setState((state) => {
				if (state.defaultProviderUpgrade !== "pending" || state.uiPrefs.defaultProvider !== undefined ||
					state.accounts !== accounts || state.installedAgents !== installed) return state;
				return choice === "auto" ? { defaultProviderUpgrade: undefined } : {
					defaultProviderUpgrade: "moved",
					uiPrefs: { ...state.uiPrefs, defaultProvider: choice },
				};
			});
		}).catch(() => {
			// Leave the previous behavior in place until the choice is known.
		});
		return () => { current = false; };
	}, [accounts, available, failed, installed, loading, pending, providers, registries]);
}
