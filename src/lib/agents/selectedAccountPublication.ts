/**
 * Tells this app's own backend which account each provider's new agents use,
 * so `dure run` starts on the same account while the app is closed. Only
 * account references leave the app; the backend keeps the last selection it
 * was sent.
 */
import { providerSupportsAccountProfiles } from "@/lib/agents/providerCredentials";
import { providerAccountDirectoryName } from "@/lib/agents/providers";
import {
	publishDureSelectedAccounts,
	registerDureProviderCredentialProfile,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

interface AccountSelectionState {
	accounts: readonly AccountProfile[];
	activeAccounts: Partial<Record<Provider, string>>;
}

interface SelectedAccountPublisherDependencies {
	/** The current selection, or null while the saved one is not loaded. */
	readState(): AccountSelectionState | null;
	register(account: AccountProfile): Promise<unknown>;
	publish(accounts: Partial<Record<Provider, string>>): Promise<void>;
}

/** The account each provider's new agents use. A provider on its default
 * login, or without account profiles, has none. */
function selectedAccounts({
	activeAccounts,
}: AccountSelectionState): Partial<Record<Provider, string>> {
	return Object.fromEntries(
		(Object.keys(PROVIDERS) as Provider[]).flatMap((provider) => {
			const accountId = activeAccounts[provider];
			return accountId && providerSupportsAccountProfiles(provider)
				? [[provider, accountId]]
				: [];
		}),
	);
}

/** Publishes the selection when it differs from the one the backend last
 * confirmed. Publications never overlap, so the newest selection lands last;
 * a failed one is tried again on the next call. */
export function createSelectedAccountPublisher(
	dependencies: SelectedAccountPublisherDependencies,
): () => Promise<void> {
	let confirmed: string | undefined;
	let publishing = false;

	const publish = async (
		state: AccountSelectionState,
		selection: Partial<Record<Provider, string>>,
	) => {
		const selected = state.accounts.filter(
			(account) => selection[account.provider] === account.id,
		);
		const registrations = await Promise.allSettled(
			selected.map(async (account) => dependencies.register(account)),
		);
		// An account that could not be registered is still the selected one: a
		// Run then names it instead of starting on an earlier selection.
		await dependencies.publish(selection);
		const refused = registrations.find(
			(registration) => registration.status === "rejected",
		);
		if (refused) throw refused.reason;
	};

	return async () => {
		if (publishing) return;
		publishing = true;
		try {
			let attempted: string | undefined;
			for (;;) {
				const state = dependencies.readState();
				if (!state) return;
				const selection = selectedAccounts(state);
				const key = JSON.stringify(selection);
				if (key === confirmed || key === attempted) return;
				attempted = key;
				try {
					await publish(state, selection);
					confirmed = key;
				} catch (error) {
					// The backend may hold either selection now.
					confirmed = undefined;
					console.warn("[selected accounts]", error);
				}
			}
		} finally {
			publishing = false;
		}
	};
}

/** Publishes the selection at startup and on every change, and tries a failed
 * publication again when the window is focused. */
export function startSelectedAccountPublication(): () => void {
	const appChannel = frontendAppChannel();
	const publishSelection = createSelectedAccountPublisher({
		readState: () =>
			useStore.persist.hasHydrated() ? useStore.getState() : null,
		register: (account) =>
			registerDureProviderCredentialProfile({
				providerId: account.provider,
				referenceId: account.id,
				profileDirectoryName: providerAccountDirectoryName(account),
			}),
		publish: (accounts) => publishDureSelectedAccounts({ appChannel, accounts }),
	});
	const publish = () => void publishSelection();
	const stopHydration = useStore.persist.onFinishHydration(publish);
	const stopStore = useStore.subscribe((state, previous) => {
		if (
			state.activeAccounts !== previous.activeAccounts ||
			state.accounts !== previous.accounts
		)
			publish();
	});
	window.addEventListener("focus", publish);
	publish();
	return () => {
		stopHydration();
		stopStore();
		window.removeEventListener("focus", publish);
	};
}
