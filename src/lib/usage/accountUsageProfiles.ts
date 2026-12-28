import { ACTIVE_PROVIDER_IDS, isActiveProvider, PROVIDERS } from "@/lib/agents/providerCatalog";
import type { AccountUsageProfileInput, UsageRecentReport } from "@/lib/ipc";
import { hasAccountReading } from "@/lib/usage/accountUsageSnapshots";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import type { AccountProfile } from "@/types";

/** Providers whose accounts the app's periodic account usage check reads. */
export const CHECKED_PROVIDERS = ([
	"codex",
	"claude",
	"antigravity",
	"grok",
] as const satisfies readonly UsageRefreshProvider[]).filter(isActiveProvider);

/** Providers whose default login the check never reads. Antigravity's is in
 * the person's keychain, which Dure never has agy use, so only Dure's own
 * Antigravity accounts get a usage line. */
const DURE_ACCOUNTS_ONLY: ReadonlySet<UsageRefreshProvider> = new Set(["antigravity"]);

/** Providers whose default login is listed only while `report` holds a
 * reading of it: most people have no Grok Build, and an older one reports no
 * plan. */
const LISTED_ONCE_READ: ReadonlySet<UsageRefreshProvider> = new Set(["grok"]);

/** Whether the check reads the provider's default login, outside any Dure
 * account; a provider it does not check reads none. */
export function readsDefaultLogin(provider: string): boolean {
	return isCheckedProvider(provider) && !DURE_ACCOUNTS_ONLY.has(provider);
}

export function isCheckedProvider(value: string): value is UsageRefreshProvider {
	return (CHECKED_PROVIDERS as readonly string[]).includes(value);
}

/** The providers with a login whose use Dure reads, in the catalog's order:
 * each gets a ring in the title bar and a switch for it in Settings. */
export function usageProviders(
	accounts: readonly AccountProfile[],
	report: UsageRecentReport | null,
): UsageRefreshProvider[] {
	return ACTIVE_PROVIDER_IDS.filter(isCheckedProvider).filter(
		(provider) =>
			(LISTED_ONCE_READ.has(provider)
				? hasAccountReading(report, provider)
				: readsDefaultLogin(provider)) ||
			accounts.some((account) => account.provider === provider),
	);
}

const USAGE_PROVIDER_NAMES: Record<UsageRefreshProvider, string> = {
	claude: "Claude",
	codex: PROVIDERS.codex.label,
	antigravity: PROVIDERS.antigravity.label,
	grok: PROVIDERS.grok.label,
};

/** A provider's name where the subject is its accounts' use, not its CLI. */
export function usageProviderName(provider: UsageRefreshProvider): string {
	return USAGE_PROVIDER_NAMES[provider];
}

/** The check's account catalog: each checked provider's default login,
 * where it is read, and its registered accounts. Credential contents are
 * never sent. */
export function accountUsageProfiles(
	accounts: readonly AccountProfile[],
): AccountUsageProfileInput[] {
	return CHECKED_PROVIDERS.flatMap((providerId) => [
		...(DURE_ACCOUNTS_ONLY.has(providerId)
			? []
			: [{ providerId, credentialId: null, directory: null }]),
		...accounts
			.filter((account) => account.provider === providerId)
			.map((account) => ({
				providerId,
				credentialId: account.id,
				directory: account.dir,
			})),
	]);
}
