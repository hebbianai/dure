// Account-profile store slice — provider credential profiles, the per-provider
// active account, and auto-switch settings.
// Extracted from store.ts as a composition slice (precedent:
// sessionRuntimeStoreSlice); implementations moved verbatim so update and
// no-op semantics are unchanged. Running Agent credentials are backend-owned
// runtime transitions and are intentionally absent from this settings slice.
import { nanoid } from "nanoid";
import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import {
	ProviderCredentialUnsupportedError,
	providerSupportsAccountProfiles,
} from "@/lib/agents/providerCredentials";
import {
	accountUsingDirectory,
	directoryName,
	loginReferenceIds,
	unlistedLoginAccounts,
} from "@/lib/agents/registeredLoginAccounts";
import type { AccountProfile, Provider } from "@/types";

/** One provider's logins in the registry of this computer's backend, and the
 * directory that holds their profile directories. */
interface RegisteredLoginRegistry {
	providerId: Provider;
	profiles: readonly RecoveryProfile[];
	policy: RecoveryPolicy | null;
	/** What the backend calls each login, by credential generation. */
	names?: ReadonlyMap<string, string> | null;
	accountsRoot: string;
}

export interface AccountProfilesStoreSlice {
	accounts: AccountProfile[];
	/** provider별 활성 계정 id (없으면 기본 계정) */
	activeAccounts: Partial<Record<Provider, string>>;

	/** Adds an account, or returns the one already using its directory, so
	 * one login keeps one entry. */
	addAccount: (a: Omit<AccountProfile, "id">) => AccountProfile;
	/** Adds the registry's logins the list lacks, such as those registered
	 * from the CLI (see unlistedLoginAccounts). */
	addRegisteredLogins: (registry: RegisteredLoginRegistry) => void;
	renameAccount: (id: string, name: string) => void;
	/** Gives accounts the names this computer's backend keeps for their
	 * logins (#2659), by account ID. */
	nameAccounts: (names: ReadonlyMap<string, string>) => void;
	removeAccount: (id: string) => void;
	setActiveAccount: (provider: Provider, id?: string) => void;
	/** Removed accounts whose own ID this computer's backend is still to
	 * forget (#3202). `removeAccount` queues each with the removal, and the
	 * account publication sends the forget and settles it, so none is lost
	 * when a window closes or the app quits. */
	accountsToForget: AccountToForget[];
	/** The backend forgot the account, refused to, or it is listed again. */
	settleAccountForget: (account: AccountToForget) => void;
}

export type AccountToForget = Pick<AccountProfile, "id" | "provider">;

const sameAccount = (a: AccountToForget, b: AccountToForget) =>
	a.id === b.id && a.provider === b.provider;

// A folder-only CLI reference can arrive before the backend forgets
// the app ID. Keep its directory only for the lifetime of the queued item.
const folders = new WeakMap<AccountToForget, string>();

export function pendingLoginIds(queued: readonly AccountToForget[], providerId: Provider, profiles: readonly RecoveryProfile[]) {
	const ids = new Set<string>();
	for (const item of queued) {
		if (item.provider !== providerId) continue;
		const folder = folders.get(item);
		if (folder) ids.add(folder);
		for (const id of loginReferenceIds(item, [{ providerId, profiles }])) ids.add(id);
	}
	return ids;
}

type AccountProfilesHostState = AccountProfilesStoreSlice;

type SliceSet = (
	updater: (
		state: AccountProfilesHostState,
	) => AccountProfilesHostState | Partial<AccountProfilesHostState>,
) => void;

export function createAccountProfilesStoreSlice(
	set: SliceSet,
	get: () => AccountProfilesHostState,
): AccountProfilesStoreSlice {
	return {
		accounts: [],
		activeAccounts: {},
		accountsToForget: [],

		addAccount: (a) => {
			if (!providerSupportsAccountProfiles(a.provider)) {
				throw new ProviderCredentialUnsupportedError(a.provider);
			}
			const existing = accountUsingDirectory(get().accounts, a);
			if (existing) return existing;
			const acc: AccountProfile = { ...a, id: `acc-${nanoid(8)}` };
			set((s) => ({ accounts: [...s.accounts, acc] }));
			return acc;
		},

		addRegisteredLogins: ({ providerId, profiles, policy, names, accountsRoot }) =>
			set((s) => {
				// A registry read from before a queued forget lands still lists
				// the removed account; it stays removed.
				const pending = pendingLoginIds(s.accountsToForget, providerId, profiles);
				const added = unlistedLoginAccounts({
					provider: providerId,
					profiles,
					policy,
					names,
					accounts: s.accounts,
					accountsRoot,
				}).filter((account) => !pending.has(account.id));
				return added.length ? { accounts: [...s.accounts, ...added] } : s;
			}),

		renameAccount: (id, name) =>
			set((s) => ({
				accounts: s.accounts.map((a) => (a.id === id ? { ...a, name } : a)),
			})),

		nameAccounts: (names) =>
			set((s) =>
				s.accounts.some((a) => names.has(a.id) && names.get(a.id) !== a.name)
					? {
							accounts: s.accounts.map((a) => {
								const name = names.get(a.id);
								return name === undefined || name === a.name ? a : { ...a, name };
							}),
						}
					: s,
			),

		removeAccount: (id) =>
			set((s) => {
				const removed = s.accounts.find((a) => a.id === id);
				const queued = removed && { id, provider: removed.provider };
				const folder = removed && directoryName(removed);
				if (queued && folder) folders.set(queued, folder);
				const activeAccounts = { ...s.activeAccounts };
				for (const k of Object.keys(activeAccounts) as Provider[]) {
					if (activeAccounts[k] === id) delete activeAccounts[k];
				}
				return {
					accounts: s.accounts.filter((a) => a.id !== id),
					activeAccounts,
					...(queued &&
					!s.accountsToForget.some((other) => sameAccount(other, queued))
						? {
								accountsToForget: [...s.accountsToForget, queued],
							}
						: {}),
				};
			}),

		settleAccountForget: (account) =>
			set((s) =>
				s.accountsToForget.some((queued) => sameAccount(queued, account))
					? {
							accountsToForget: s.accountsToForget.filter(
								(queued) => !sameAccount(queued, account),
							),
						}
					: s,
			),

		setActiveAccount: (provider, id) => {
			if (!providerSupportsAccountProfiles(provider)) {
				throw new ProviderCredentialUnsupportedError(provider);
			}
			set((s) => ({
				activeAccounts: {
					...s.activeAccounts,
					[provider]: id,
				},
			}));
		},

	};
}
