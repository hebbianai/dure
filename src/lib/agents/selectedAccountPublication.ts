/**
 * The native server gets the page's current launch decisions. The backend on
 * this computer gets the app's accounts: it registers every account the app
 * lists, forgets the one a person removes, and keeps the account selected
 * for each provider's new agents for Runs started while the app is closed
 * (#3202). Its registry is then the one list of the app's accounts, which a
 * phone and the backend's own usage check read.
 */
import { providerSupportsAccountProfiles } from "@/lib/agents/providerCredentials";
import { ACTIVE_PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { forgetDureProviderCredentialProfile } from "@/lib/ipc/dureAccountNames";
import { dureBackendRefusedForGood } from "@/lib/ipc/dureBackend";
import {
	publishDureSelectedAccounts,
	registerDureProviderCredentialProfile,
	validateCredentialProfileRegistration,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import {
	type AccountSelectionState,
	cliRunAccountAnswers,
	launchAccountRegistration,
} from "@/lib/cli/cliRunAccount";
import { publishCliLaunchAnswers } from "@/lib/ipc/cliLaunchAnswers";
import { agentSpawnInteractionPreference } from "@/lib/agents/agentSpawnInteractionPreference";
import { useStore } from "@/store";
import type { AccountToForget } from "@/lib/agents/accountProfilesStoreSlice";
import type { AccountProfile, Provider } from "@/types";

type ListedAccount = Pick<AccountProfile, "id" | "provider" | "dir">;

type AccountPublicationState = AccountSelectionState & {
	readonly accountsToForget: readonly AccountToForget[];
};

interface SelectedAccountPublisherDependencies {
	/** The current selection, or null while the saved one is not loaded. */
	readState(): AccountPublicationState | null;
	register(account: ListedAccount): Promise<unknown>;
	forget(account: AccountToForget): Promise<unknown>;
	/** The forget of `account` needs sending no more. */
	settle(account: AccountToForget): void;
	publish(accounts: Partial<Record<Provider, string>>): Promise<void>;
}

/** The accounts the backend can register: those of a provider with account
 * profiles, in a folder the registry accepts. */
function registrableAccounts({
	accounts,
}: AccountSelectionState): ListedAccount[] {
	return accounts.flatMap(({ id, provider, dir }) => {
		if (!providerSupportsAccountProfiles(provider)) return [];
		try {
			validateCredentialProfileRegistration(
				launchAccountRegistration({ id, provider, dir }),
			);
		} catch {
			return [];
		}
		return [{ id, provider, dir }];
	});
}

const accountKey = ({ provider, id }: AccountToForget) => `${provider}:${id}`;

/** The account each provider's new agents use. A provider on its default
 * login, or without account profiles, has none. */
function selectedAccounts({
	activeAccounts,
}: AccountSelectionState): Partial<Record<Provider, string>> {
	return Object.fromEntries(
		ACTIVE_PROVIDER_IDS.flatMap((provider) => {
			const accountId = activeAccounts[provider];
			return accountId && providerSupportsAccountProfiles(provider)
				? [[provider, accountId]]
				: [];
		}),
	);
}

/** Registers every listed account and publishes the selection when they
 * differ from what the backend last confirmed, and first forgets each
 * account a person removed. Publications never overlap, so the newest lands
 * last. An account is registered once, until its folder changes, and a
 * forget is sent until it lands: a failure the backend may get past is
 * tried again on the next call, and what it refused for good stays
 * refused. */
export function createSelectedAccountPublisher(
	dependencies: SelectedAccountPublisherDependencies,
): () => Promise<void> {
	/** Each account's folder as the backend took or refused it. */
	const settled = new Map<string, string>();
	/** The selection the backend last took. */
	let publishedSelection: string | undefined;
	/** The forgets sent since this call began. */
	const tried = new Set<string>();
	const due = () =>
		(dependencies.readState()?.accountsToForget ?? []).filter(
			(account) => !tried.has(accountKey(account)),
		);
	const forgets: PendingWork = {
		start: () => tried.clear(),
		pending: () => due().length > 0,
		async send() {
			const listed = new Set(
				(dependencies.readState()?.accounts ?? []).map(accountKey),
			);
			await Promise.all(
				due().map(async (account) => {
					tried.add(accountKey(account));
					// An account listed again under the same ID stays registered.
					if (!listed.has(accountKey(account))) {
						try {
							await dependencies.forget(account);
							settled.delete(accountKey(account));
						} catch (error) {
							console.warn("[account registrations]", error);
							if (!dureBackendRefusedForGood(error)) return;
						}
					}
					dependencies.settle(account);
				}),
			);
		},
	};
	const register = async (accounts: readonly ListedAccount[]) => {
		const sent = await Promise.allSettled(
			accounts.map((account) => dependencies.register(account)),
		);
		let passing: { error: unknown } | undefined;
		sent.forEach((result, index) => {
			if (result.status === "rejected") {
				console.warn("[account registrations]", result.reason);
				if (!dureBackendRefusedForGood(result.reason)) {
					passing ??= { error: result.reason };
					return;
				}
			}
			settled.set(accountKey(accounts[index]), accounts[index].dir);
		});
		return passing;
	};
	return selectionPublisher(
		dependencies.readState,
		(state) => ({
			accounts: registrableAccounts(state),
			selection: selectedAccounts(state),
		}),
		async (_, { accounts, selection }) => {
			const unsettled = accounts.filter(
				(account) => settled.get(accountKey(account)) !== account.dir,
			);
			const selected = (account: ListedAccount) =>
				selection[account.provider] === account.id;
			// The selected accounts go first, so a Run finds them registered. One
			// that could not be is still the selected one: a Run then names it
			// instead of starting on an earlier selection.
			const first = await register(unsettled.filter(selected));
			const selectionKey = JSON.stringify(selection);
			if (selectionKey !== publishedSelection) {
				publishedSelection = undefined;
				await dependencies.publish(selection);
				publishedSelection = selectionKey;
			}
			const rest = await register(
				unsettled.filter((account) => !selected(account)),
			);
			const passing = first ?? rest;
			if (passing) throw passing.error;
		},
		forgets,
	);
}

/** Work a publisher sends before each snapshot. `start` begins a call, and
 * what `send` leaves pending then waits for the next one. */
interface PendingWork {
	start(): void;
	pending(): boolean;
	send(): Promise<void>;
}

/** Each destination confirms its own last snapshot. A slow backend must
 * never delay publication to the native server. */
function selectionPublisher<State, Snapshot>(
	readState: () => State | null,
	project: (state: State) => Snapshot,
	publish: (state: State, snapshot: Snapshot) => Promise<void>,
	work?: PendingWork,
) {
	let confirmed: string | undefined;
	let publishing = false;
	return async () => {
		if (publishing) return;
		publishing = true;
		work?.start();
		try {
			let attempted: string | undefined;
			for (;;) {
				if (work?.pending()) await work.send();
				const state = readState();
				if (!state) return;
				const selection = project(state);
				const key = JSON.stringify(selection);
				if (key === confirmed || key === attempted) {
					if (work?.pending()) continue;
					return;
				}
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
		forget: ({ provider, id }) =>
			forgetDureProviderCredentialProfile({ providerId: provider, referenceId: id }),
		settle: (account) => useStore.getState().settleAccountForget(account),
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
			state.accounts !== previous.accounts ||
			state.accountsToForget !== previous.accountsToForget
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
