import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import { resolveDefaultProvider } from "@/lib/agents/defaultProvider";
import { accountOfLoginId, unlistedLoginAccounts } from "@/lib/agents/registeredLoginAccounts";
import type { AccountLoginIdentity } from "@/lib/ipc/system";
import { readsDefaultLogin } from "@/lib/usage/accountUsageProfiles";
import type { AccountProfile, Provider } from "@/types";

/** Read the local account list, including registrations made outside the
 * desktop. Do not add accounts to the app, select one or request usage. */
export async function upgradedDefaultProvider(
	providers: readonly Provider[],
	available: readonly Provider[],
	registries: ReadonlyMap<Provider, BackendLoginRegistry>,
	accounts: readonly AccountProfile[],
	accountsRoot: string,
	read: (provider: Provider, dir?: string) => Promise<Pick<AccountLoginIdentity, "status">>,
	installed: readonly Provider[] | undefined,
	failed: ReadonlySet<Provider> = new Set(),
): Promise<"pending" | "auto" | Provider> {
	if (!installed || !available.length) return "pending";
	const uncertain = new Set(failed);
	const logins: { provider: Provider; dir?: string }[] = [];
	for (const provider of providers) {
		if (failed.has(provider)) continue;
		const registry = registries.get(provider);
		if (!registry) return "pending";
		const local = [
			...accounts.filter((account) => account.provider === provider),
			...unlistedLoginAccounts({ ...registry, provider, accounts, accountsRoot }),
		];
		// Different IDs may name one login. Every generation needs a known home.
		const mapped = new Set(registry.profiles.flatMap((profile) =>
			accountOfLoginId(local, profile.referenceId) ? [profile.credentialGeneration] : [],
		));
		if (registry.profiles.some((profile) => !mapped.has(profile.credentialGeneration)))
			uncertain.add(provider);
		logins.push(...local);
		if (readsDefaultLogin(provider)) logins.push({ provider });
	}
	const statuses = await Promise.all(logins.map(({ provider, dir }) =>
		read(provider, dir).then((identity) => identity.status, () => "unknown"),
	));
	const signedIn = new Set<Provider>();
	statuses.forEach((status, i) => {
		const { provider } = logins[i];
		if (status === "authenticated") signedIn.add(provider);
		else if (status !== "unauthenticated") uncertain.add(provider);
	});
	// Two confirmed services settle the upgrade even if another login
	// cannot be checked. Pin exactly the choice the previous Auto made.
	if (signedIn.size > 1) return resolveDefaultProvider(undefined, available, installed);
	return [...uncertain].some((provider) => !signedIn.has(provider)) ? "pending" : "auto";
}
