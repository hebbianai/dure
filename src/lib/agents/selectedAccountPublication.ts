/**
 * The native server gets the page's current launch decisions. The backend
 * keeps the selected account references for Runs while the app is closed.
 */
import { providerSupportsAccountProfiles } from "@/lib/agents/providerCredentials";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import {
	publishDureSelectedAccounts,
	registerDureProviderCredentialProfile,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import {
	type AccountSelectionState,
	cliRunAccountAnswers,
	launchAccountRegistration,
} from "@/lib/cli/cliRunAccount";
import { publishCliLaunchAnswers } from "@/lib/ipc/cliLaunchAnswers";
import { agentSpawnInteractionPreference } from "@/lib/workspace/pane/interfaceMode";
import { useStore } from "@/store";
import type { AccountProfile, Provider } from "@/types";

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
		PROVIDER_IDS.flatMap((provider) => {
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
	return selectionPublisher(
		dependencies.readState,
		selectedAccounts,
		async (state, selection) => {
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
		},
	);
}

/** Each destination confirms its own last snapshot. A slow backend must
 * never delay publication to the native server. */
function selectionPublisher<State, Snapshot>(
	readState: () => State | null,
	project: (state: State) => Snapshot,
	publish: (state: State, snapshot: Snapshot) => Promise<void>,
) {
	let confirmed: string | undefined;
	let publishing = false;
	return async () => {
		if (publishing) return;
		publishing = true;
		try {
			let attempted: string | undefined;
			for (;;) {
				const state = readState();
				if (!state) return;
				const selection = project(state);
				const key = JSON.stringify(selection);
				if (key === confirmed || key === attempted) return;
				attempted = key;
				try {
					await publish(state, selection);
					confirmed = key;
				} catch (error) {
					// The destination may hold either snapshot now.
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
	const readState = () =>
		useStore.persist.hasHydrated() ? useStore.getState() : null;
	const publishAnswers = selectionPublisher(
		readState,
		(state) => ({
			...cliRunAccountAnswers(state),
			interactionPreference:
				agentSpawnInteractionPreference(state.uiPrefs) ?? null,
		}),
		(_, answers) => publishCliLaunchAnswers(answers),
	);
	const publishSelection = createSelectedAccountPublisher({
		readState,
		register: (account) =>
			registerDureProviderCredentialProfile(launchAccountRegistration(account)),
		publish: (accounts) =>
			publishDureSelectedAccounts({ appChannel, accounts }),
	});
	const publish = () => {
		void publishAnswers();
		void publishSelection();
	};
	const stopHydration = useStore.persist.onFinishHydration(publish);
	const stopStore = useStore.subscribe((state, previous) => {
		if (
			state.activeAccounts !== previous.activeAccounts ||
			state.accounts !== previous.accounts
		)
			publish();
		else if (
			state.uiPrefs.defaultAgentPane !== previous.uiPrefs.defaultAgentPane
		)
			void publishAnswers();
	});
	window.addEventListener("focus", publish);
	publish();
	return () => {
		stopHydration();
		stopStore();
		window.removeEventListener("focus", publish);
	};
}
