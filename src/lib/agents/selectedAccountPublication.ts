/**
 * The native server gets the page's current launch decisions. The backend on
 * this computer gets the app's accounts: it registers every account the app
 * lists, forgets the one a person removes, and keeps the account selected
 * for each provider's new agents for Runs started while the app is closed
 * (#3202). Its registry is then the one list of the app's accounts, which a
 * phone and the backend's own usage check read.
 */
import { providerSupportsAccountProfiles } from "@/lib/agents/providerCredentials";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { forgetDureProviderCredentialProfile } from "@/lib/ipc/dureAccountNames";
import { dureBackendUnreachable } from "@/lib/ipc/dureBackend";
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
import { agentSpawnInteractionPreference } from "@/lib/workspace/pane/interfaceMode";
import { useStore } from "@/store";
import type { AccountProfile, Provider } from "@/types";

type ListedAccount = Pick<AccountProfile, "id" | "provider" | "dir">;
type RemovedAccount = Pick<AccountProfile, "id" | "provider">;

interface SelectedAccountPublisherDependencies {
	/** The current selection, or null while the saved one is not loaded. */
	readState(): AccountSelectionState | null;
	register(account: ListedAccount): Promise<unknown>;
	forget(account: RemovedAccount): Promise<unknown>;
	publish(accounts: Partial<Record<Provider, string>>): Promise<void>;
}

interface SelectedAccountPublisher {
	(): Promise<void>;
	/** Forgets the registration of an account the app no longer lists, before
	 * anything else this publisher sends, so a registration already on its
	 * way can't bring it back. */
	forget(account: RemovedAccount): Promise<void>;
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

const accountKey = ({ provider, id }: RemovedAccount) => `${provider}:${id}`;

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

/** Registers every listed account and publishes the selection when they
 * differ from what the backend last confirmed, and forgets each removed
 * account first. Publications never overlap, so the newest lands last; a
 * failed one is tried again on the next call, and so is a forget the backend
 * never answered. */
export function createSelectedAccountPublisher(
	dependencies: SelectedAccountPublisherDependencies,
): SelectedAccountPublisher {
	const forgetting = new Map<string, RemovedAccount>();
	let unanswered: RemovedAccount[] = [];
	const forgets: PendingWork = {
		start() {
			for (const account of unanswered) {
				forgetting.set(accountKey(account), account);
			}
			unanswered = [];
		},
		pending: () => forgetting.size > 0,
		async send() {
			const listed = new Set(
				(dependencies.readState()?.accounts ?? []).map(accountKey),
			);
			// An account listed again, under the same ID, stays registered.
			const removed = [...forgetting.values()].filter(
				(account) => !listed.has(accountKey(account)),
			);
			forgetting.clear();
			const sent = await Promise.allSettled(
				removed.map((account) => dependencies.forget(account)),
			);
			sent.forEach((result, index) => {
				if (result.status === "fulfilled") return;
				console.warn("[account registrations]", result.reason);
				if (dureBackendUnreachable(result.reason)) unanswered.push(removed[index]);
			});
		},
	};
	const publish = selectionPublisher(
		dependencies.readState,
		(state) => ({
			accounts: registrableAccounts(state),
			selection: selectedAccounts(state),
		}),
		async (_, { accounts, selection }) => {
			const registrations = await Promise.allSettled(
				accounts.map(async (account) => dependencies.register(account)),
			);
			// An account that could not be registered is still the selected one: a
			// Run then names it instead of starting on an earlier selection.
			await dependencies.publish(selection);
			const refused = registrations.find(
				(registration) => registration.status === "rejected",
			);
			if (refused) throw refused.reason;
		},
		forgets,
	);
	return Object.assign(() => publish(), {
		forget(account: RemovedAccount) {
			forgetting.set(accountKey(account), account);
			return publish();
		},
	});
}

/** Work a publisher sends before each snapshot: what one call adds is sent
 * in that call, and what `send` keeps for later goes at the next `start`. */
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
		work?.start();
		if (publishing) return;
		publishing = true;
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
		forget: forgetDirectly,
		publish: (accounts) =>
			publishDureSelectedAccounts({ appChannel, accounts }),
	});
	running = publishSelection;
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
		if (running === publishSelection) running = undefined;
	};
}

const forgetDirectly = ({ provider, id }: RemovedAccount) =>
	forgetDureProviderCredentialProfile({ providerId: provider, referenceId: id });

let running: SelectedAccountPublisher | undefined;

/** Forgets the registration of an account a person removed from the app
 * (#3202), through the running publication so it lands after any
 * registration of the account already on its way. Only the account's own ID
 * goes: another ID the same login has, such as one the CLI registered, stays.
 * Best effort, as the rest of the removal: a backend that can't forget keeps
 * the registration. */
export function forgetAccountRegistration(account: RemovedAccount): void {
	if (running) {
		void running.forget(account);
		return;
	}
	void forgetDirectly(account).catch((error: unknown) =>
		console.warn("[account registrations]", error),
	);
}
