import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import type { BlockedProfile } from "@/lib/ipc/dureAccountRecovery";
import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
import type { AccountProfile, Provider } from "@/types";

// The backend's credential registry owns which logins are registered on its
// host; the app's account list names and locates them for this computer. The
// app registers a directory under its account ID and the CLI under the
// directory name, so one login (one credential generation) can carry several
// IDs. These rules merge the two lists without showing one login twice.

/** One registered login: its credential generation and every ID registered
 * for it, in registry order. */
interface RegisteredLogin {
	credentialGeneration: string;
	referenceIds: string[];
}

function registeredLogins(
	profiles: readonly RecoveryProfile[],
): RegisteredLogin[] {
	const logins = new Map<string, string[]>();
	for (const { credentialGeneration, referenceId } of profiles) {
		const ids = logins.get(credentialGeneration) ?? [];
		if (!ids.includes(referenceId)) ids.push(referenceId);
		logins.set(credentialGeneration, ids);
	}
	return [...logins].map(([credentialGeneration, referenceIds]) => ({
		credentialGeneration,
		referenceIds,
	}));
}

const DIRECTORY_NAME = /^[A-Za-z0-9_-]+$/;

/** The account's profile directory: the last segment of its path, which on
 * Windows is written with backslashes. Every profile directory sits in one
 * accounts folder, so its name identifies it whichever root the path was
 * written under. */
export function directoryName(account: Pick<AccountProfile, "dir">) {
	return account.dir.split(/[\\/]/).filter(Boolean).pop();
}

/** The listed account that uses the same profile directory, which is the
 * same login. */
export function accountUsingDirectory(
	accounts: readonly AccountProfile[],
	{ provider, dir }: Pick<AccountProfile, "provider" | "dir">,
): AccountProfile | undefined {
	const name = directoryName({ dir });
	return accounts.find(
		(account) => account.provider === provider && directoryName(account) === name,
	);
}

/** The listed account a login's ID names: the account with that ID, else the
 * one whose profile directory the ID names, as the ID the CLI registers for
 * a directory does. That is the same login under another of its IDs, so
 * every surface that names or marks an agent's account asks here. The
 * directory's name must be the ID exactly, and only one of `accounts` may
 * have it: of two folders with one name the ID names neither, since a wrong
 * account would be marked as the one in use and a real switch to it refused. */
export function accountOfLoginId<
	Account extends Pick<AccountProfile, "id"> &
		Partial<Pick<AccountProfile, "dir">>,
>(accounts: readonly Account[], id: string): Account | undefined {
	const listed = accounts.find((account) => account.id === id);
	if (listed) return listed;
	const using = accounts.filter(
		({ dir }) => dir !== undefined && directoryName({ dir }) === id,
	);
	return using.length === 1 ? using[0] : undefined;
}

/** Whether `id` names one of the provider's profile directories, as the ID
 * the CLI registers for a directory does. */
function namesProviderDirectory(provider: Provider, id: string): boolean {
	const prefix = `${provider}-`;
	return (
		id.startsWith(prefix) && id.length > prefix.length && DIRECTORY_NAME.test(id)
	);
}

/** Whether the backend, not the app, registered this account: the CLI
 * registers a directory under its own name, so the account's ID is its
 * directory's name. */
function registeredOutsideApp(account: AccountProfile): boolean {
	return (
		account.id === directoryName(account) &&
		namesProviderDirectory(account.provider, account.id)
	);
}

/**
 * Whether removing the account from the app's list would not stick: the
 * backend, not the app, registered it, and the latest read of its provider's
 * registry still lists it (or none came back), so the next sync lists it
 * again. The backend has no way to unregister a login.
 */
export function registryKeeps(
	account: AccountProfile,
	snapshots:
		| readonly { providerId: string; profiles: readonly RecoveryProfile[] }[]
		| undefined,
): boolean {
	if (!registeredOutsideApp(account)) return false;
	const snapshot = snapshots?.find(
		({ providerId }) => providerId === account.provider,
	);
	return (
		!snapshot ||
		snapshot.profiles.some(({ referenceId }) => referenceId === account.id)
	);
}

/** Every ID registered for the login of `account` in the registry last
 * read, or its own ID alone when the registry doesn't list it. */
export function loginReferenceIds(
	account: Pick<AccountProfile, "id" | "provider">,
	snapshots:
		| readonly { providerId: string; profiles: readonly RecoveryProfile[] }[]
		| undefined,
): string[] {
	const profiles =
		snapshots?.find(({ providerId }) => providerId === account.provider)
			?.profiles ?? [];
	return (
		registeredLogins(profiles).find(({ referenceIds }) =>
			referenceIds.includes(account.id),
		)?.referenceIds ?? [account.id]
	);
}

/**
 * Whether an account's login leaves the app's list with it, so the name its
 * backend keeps should go too once the account is removed (#2659). It stays
 * when another ID of the login names its profile directory, as the ID the
 * CLI registers does: the next sync lists the login again under that ID and
 * the backend's name. Without a read of the registry, it leaves.
 */
export function loginLeavesWithAccount(
	account: Pick<AccountProfile, "id" | "provider">,
	snapshots:
		| readonly { providerId: string; profiles: readonly RecoveryProfile[] }[]
		| undefined,
): boolean {
	return !loginReferenceIds(account, snapshots).some(
		(id) => id !== account.id && namesProviderDirectory(account.provider, id),
	);
}

/**
 * The provider's registered logins the app's account list lacks, as entries
 * of that list. A login already has one when an account's ID is one of its
 * IDs or an account uses its directory. The backend keeps directories
 * private, so a login is found under `accountsRoot` by an ID that names its
 * directory, which is what the CLI registers; a login without one is left
 * out. It is named as its backend names it (`names`, by credential
 * generation), else as the recovery policy does, else as the app names its
 * own directories: the part after the provider's prefix.
 */
export function unlistedLoginAccounts({
	provider,
	profiles,
	policy,
	names,
	accounts,
	accountsRoot,
}: {
	provider: Provider;
	profiles: readonly RecoveryProfile[];
	policy: RecoveryPolicy | null;
	names?: ReadonlyMap<string, string> | null;
	accounts: readonly AccountProfile[];
	accountsRoot: string;
}): AccountProfile[] {
	const ids = new Set(
		accounts
			.filter((account) => account.provider === provider)
			.map((account) => account.id),
	);
	const policyNames = new Map(
		(policy?.accounts ?? []).map((account) => [
			account.profile.referenceId,
			account.name.trim(),
		]),
	);
	return registeredLogins(
		profiles.filter((profile) => profile.providerId === provider),
	).flatMap(({ credentialGeneration, referenceIds }) => {
		if (referenceIds.some((id) => ids.has(id))) return [];
		const id = referenceIds.find((candidate) =>
			namesProviderDirectory(provider, candidate),
		);
		if (!id) return [];
		const dir = `${accountsRoot}/${id}`;
		if (accountUsingDirectory(accounts, { provider, dir })) return [];
		return [
			{
				id,
				provider,
				name:
					names?.get(credentialGeneration) ||
					policyNames.get(id) ||
					id.slice(provider.length + 1),
				dir,
			},
		];
	});
}

/** A login offered under one of its IDs: one of this computer's accounts
 * (with its profile directory), or a login a backend registered, with what
 * that backend observed of it on its host when that was read. */
interface AccountChoiceBlocked {
	readonly check: string;
	readonly names: readonly string[];
	readonly more: number;
}

export interface AccountChoice {
	id: string;
	name: string;
	/** Nothing names the login (no app account, policy or folder name), so
	 * `name` is its ID: a screen shows it as unnamed, never the ID alone. */
	unnamed?: true;
	dir?: string;
	reading?: RegisteredLoginReading;
	/** Conflicting own entries in this account's folder reported read-only by
	 * `provider_recovery.get` (`blockedProfiles`, #3530). */
	blocked?: AccountChoiceBlocked;
}

/** The profile directory a login registered under `id` lives in on its
 * backend's host, when the ID names one, as the CLI registers a folder. */
export function registeredLoginDirectory(
	provider: Provider,
	id: string,
): string | undefined {
	return namesProviderDirectory(provider, id) ? id : undefined;
}

/** The profile directory of the login `id` names, when any of the IDs
 * registered for that login names it. */
export function loginDirectoryAmong(
	provider: Provider,
	id: string,
	profiles: readonly RecoveryProfile[],
): string | undefined {
	return loginReferenceIds({ id, provider }, [{ providerId: provider, profiles }])
		.map((ref) => registeredLoginDirectory(provider, ref))
		.find((directory) => directory !== undefined);
}

/** A registered login under `id` that no app account or policy names: named
 * as the app names its own directories, by the part after the provider's
 * prefix (`claude-work` is "work"), else unnamed. */
export function registeredLoginChoice(
	provider: Provider,
	id: string,
): AccountChoice {
	return registeredLoginDirectory(provider, id)
		? { id, name: id.slice(provider.length + 1) }
		: { id, name: id, unnamed: true };
}

/** What a backend that observed its logins knows of one it served nothing
 * for: neither its sign-in nor its use. */
const UNOBSERVED: RegisteredLoginReading = { signedIn: null, usage: null };

/** One choice per login, and the choice ID for any ID of a login. */
export interface AccountChoices {
	choices: AccountChoice[];
	choiceOf(id: string): string;
}

/**
 * One choice per login of the provider on a backend, from the IDs it
 * registered, the accounts its recovery policy names and the app's
 * `accounts` (those of this computer's backend only), in that order. An app
 * account is the login whose IDs hold its ID or its directory's name, and
 * names it; else the policy's name, else `registeredLoginChoice`. A login
 * keeps the ID its policy names, so saving the policy changes no ID its
 * recovery groups match; else the app account's ID when registered, else an
 * ID naming its directory, else its first ID. When the backend observed its
 * logins (`readings`, by credential generation), each login it registered
 * carries what it observed, also nothing. A name the backend keeps for a
 * login (`names`, by credential generation) comes before every other
 * (#2659).
 */
export function accountChoices({
	provider,
	profiles,
	policy,
	accounts,
	readings,
	names,
	blockedProfiles,
}: {
	provider: Provider;
	profiles: readonly RecoveryProfile[];
	policy: RecoveryPolicy | null;
	accounts: readonly AccountProfile[];
	readings?: ReadonlyMap<string, RegisteredLoginReading> | null;
	names?: ReadonlyMap<string, string> | null;
	blockedProfiles?: readonly BlockedProfile[] | null;
}): AccountChoices {
	const ofProvider = (profile: RecoveryProfile) =>
		profile.providerId === provider;
	const blockedByGeneration = new Map<string, AccountChoiceBlocked>();
	for (const entry of blockedProfiles ?? []) {
		if (entry.profile.providerId === provider) {
			blockedByGeneration.set(entry.profile.credentialGeneration, {
				check: entry.check,
				names: entry.entries,
				more: entry.more,
			});
		}
	}
	const policyAccounts = (policy?.accounts ?? []).filter(({ profile }) =>
		ofProvider(profile),
	);
	const named = new Map(
		policyAccounts.map((account) => [account.profile.referenceId, account.name]),
	);
	const own = accounts.filter((account) => account.provider === provider);
	const choiceIds = new Map<string, string>();
	const choices: AccountChoice[] = [];
	// The registry has each ID's current generation; the policy may still
	// name an ID under one its directory has since replaced.
	const registered = profiles.filter(ofProvider);
	const registeredIds = new Set(registered.map(({ referenceId }) => referenceId));
	const logins = registeredLogins([
		...registered,
		...policyAccounts
			.map(({ profile }) => profile)
			.filter(({ referenceId }) => !registeredIds.has(referenceId)),
	]);
	for (const { credentialGeneration, referenceIds } of logins) {
		const account =
			own.find((entry) => referenceIds.includes(entry.id)) ??
			own.find((entry) => referenceIds.includes(directoryName(entry) ?? ""));
		const id =
			referenceIds.find((ref) => named.has(ref)) ??
			(account && referenceIds.includes(account.id) ? account.id : undefined) ??
			referenceIds.find((ref) => namesProviderDirectory(provider, ref)) ??
			referenceIds[0];
		const name =
			names?.get(credentialGeneration) ?? account?.name ?? named.get(id);
		const blocked = blockedByGeneration.get(credentialGeneration);
		choices.push({
			...(name === undefined
				? registeredLoginChoice(provider, id)
				: { id, name }),
			...(readings
				? { reading: readings.get(credentialGeneration) ?? UNOBSERVED }
				: {}),
			...(blocked ? { blocked } : {}),
		});
		for (const ref of [...referenceIds, ...(account ? [account.id] : [])])
			choiceIds.set(ref, id);
	}
	for (const account of own) {
		if (choiceIds.has(account.id)) continue;
		choices.push({ id: account.id, name: account.name });
		choiceIds.set(account.id, account.id);
	}
	return { choices, choiceOf: (id) => choiceIds.get(id) ?? id };
}

/** An account's name in the app and the one its backend keeps for its login
 * (#2659): the backend owns a login's name, so an account whose login it
 * named takes that name (`adopt`, by account ID). An account whose login it
 * registered without a name hands its own name over (`handOver`, with the ID
 * the login is registered under), once: after that the backend has one. The
 * name the app made up for a login the CLI registered (its folder's) is no
 * one's, so it is not handed over. */
export function accountNameSync({
	provider,
	profiles,
	names,
	accounts,
}: {
	provider: Provider;
	profiles: readonly RecoveryProfile[];
	names: ReadonlyMap<string, string>;
	accounts: readonly AccountProfile[];
}): {
	adopt: Map<string, string>;
	handOver: { account: AccountProfile; referenceId: string }[];
} {
	const adopt = new Map<string, string>();
	const handOver: { account: AccountProfile; referenceId: string }[] = [];
	const registered = profiles.filter((profile) => profile.providerId === provider);
	for (const account of accounts) {
		if (account.provider !== provider) continue;
		const directory = directoryName(account);
		const profile =
			registered.find(({ referenceId }) => referenceId === account.id) ??
			registered.find(({ referenceId }) => referenceId === directory);
		if (!profile) continue;
		const name = names.get(profile.credentialGeneration);
		const madeUp =
			registeredOutsideApp(account) &&
			account.name === account.id.slice(provider.length + 1);
		if (name === undefined) {
			if (!madeUp) handOver.push({ account, referenceId: profile.referenceId });
		} else if (name !== account.name) adopt.set(account.id, name);
	}
	return { adopt, handOver };
}

/**
 * The execution profile that runs an agent on the login a backend
 * registered under `id`, as `dure run --account` does: that ID and the
 * login's current credential generation, so the backend launches exactly
 * the login it listed and copies nothing. Undefined when the backend
 * registered no such ID.
 */
export function registeredLoginProfile(
	profiles: readonly RecoveryProfile[],
	id: string,
): AgentExecutionProfileV1 | undefined {
	const profile = profiles.find(({ referenceId }) => referenceId === id);
	return (
		profile && {
			kind: "credential_reference",
			reference_id: profile.referenceId,
			credential_generation: profile.credentialGeneration,
		}
	);
}
