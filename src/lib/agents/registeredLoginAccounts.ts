import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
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

/** The account's profile directory: the last segment of its path. Every
 * profile directory sits in one accounts folder, so its name identifies it
 * whichever root the path was written under. */
function directoryName(account: Pick<AccountProfile, "dir">) {
	return account.dir.split("/").filter(Boolean).pop();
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
 * directory's name. The backend keeps listing it, so the app cannot remove
 * it. */
export function registeredOutsideApp(account: AccountProfile): boolean {
	return (
		account.id === directoryName(account) &&
		namesProviderDirectory(account.provider, account.id)
	);
}

/**
 * The provider's registered logins the app's account list lacks, as entries
 * of that list. A login already has one when an account's ID is one of its
 * IDs or an account uses its directory. The backend keeps directories
 * private, so a login is found under `accountsRoot` by an ID that names its
 * directory, which is what the CLI registers; a login without one is left
 * out. It is named as the recovery policy names it, else as the app names
 * its own directories: the part after the provider's prefix.
 */
export function unlistedLoginAccounts({
	provider,
	profiles,
	policy,
	accounts,
	accountsRoot,
}: {
	provider: Provider;
	profiles: readonly RecoveryProfile[];
	policy: RecoveryPolicy | null;
	accounts: readonly AccountProfile[];
	accountsRoot: string;
}): AccountProfile[] {
	const ids = new Set(
		accounts
			.filter((account) => account.provider === provider)
			.map((account) => account.id),
	);
	const names = new Map(
		(policy?.accounts ?? []).map((account) => [
			account.profile.referenceId,
			account.name.trim(),
		]),
	);
	return registeredLogins(
		profiles.filter((profile) => profile.providerId === provider),
	).flatMap(({ referenceIds }) => {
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
				name: names.get(id) || id.slice(provider.length + 1),
				dir,
			},
		];
	});
}

/** A login offered under one of its IDs. */
export interface AccountChoice {
	id: string;
	name: string;
}

/**
 * One choice per login on a backend, from the IDs it registered, the
 * accounts its recovery policy names and the app's `accounts` (those of this
 * computer's backend only), in that order. A login shows under the app
 * account's ID and name when the app lists it, else under the ID the policy
 * names, else its first ID. `choiceOf` gives the choice ID for any ID of a
 * login.
 */
export function accountChoices({
	profiles,
	policy,
	accounts,
}: {
	profiles: readonly RecoveryProfile[];
	policy: RecoveryPolicy | null;
	accounts: readonly AccountProfile[];
}): { choices: AccountChoice[]; choiceOf(id: string): string } {
	const named = new Map(
		(policy?.accounts ?? []).map((account) => [
			account.profile.referenceId,
			account.name,
		]),
	);
	const choiceIds = new Map<string, string>();
	const choices: AccountChoice[] = [];
	const logins = registeredLogins([
		...profiles,
		...(policy?.accounts ?? []).map((account) => account.profile),
	]);
	for (const { referenceIds } of logins) {
		const account = accounts.find((entry) => referenceIds.includes(entry.id));
		const id =
			account?.id ?? referenceIds.find((ref) => named.has(ref)) ?? referenceIds[0];
		choices.push({ id, name: account?.name ?? named.get(id) ?? id });
		for (const ref of referenceIds) choiceIds.set(ref, id);
	}
	for (const account of accounts) {
		if (choiceIds.has(account.id)) continue;
		choices.push({ id: account.id, name: account.name });
		choiceIds.set(account.id, account.id);
	}
	return { choices, choiceOf: (id) => choiceIds.get(id) ?? id };
}
