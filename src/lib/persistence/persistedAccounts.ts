import { providerSupportsAccountProfiles } from "@/lib/agents/providerCredentials";
import { PROVIDERS, type AccountProfile, type Provider } from "@/types";

export function normalizePersistedActiveAccounts(
  value: unknown,
  accounts: AccountProfile[],
): Partial<Record<Provider, string>> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  const normalized: Partial<Record<Provider, string>> = {};
  for (const [candidateProvider, candidateId] of Object.entries(value)) {
    if (
      !(candidateProvider in PROVIDERS) ||
      typeof candidateId !== "string"
    ) {
      continue;
    }
    const provider = candidateProvider as Provider;
    if (!providerSupportsAccountProfiles(provider)) continue;
    if (
      accounts.some(
        (account) =>
          account.id === candidateId && account.provider === provider,
      )
    ) {
      normalized[provider] = candidateId;
    }
  }
  return normalized;
}

/** The removed accounts whose ID the backend is still to forget (#3202), as
 * a load reads them: one entry an ID, of a provider this app knows. */
export function normalizePersistedAccountsToForget(
  value: unknown,
): Pick<AccountProfile, "id" | "provider">[] {
  if (!Array.isArray(value)) return [];
  const queued = new Map<string, Pick<AccountProfile, "id" | "provider">>();
  for (const entry of value) {
    if (!entry || typeof entry !== "object") continue;
    const { id, provider: providerName } = entry as Record<string, unknown>;
    if (typeof id !== "string" || !id || typeof providerName !== "string") continue;
    if (!(providerName in PROVIDERS) || queued.has(id)) continue;
    queued.set(id, { id, provider: providerName as Provider });
  }
  return [...queued.values()];
}
