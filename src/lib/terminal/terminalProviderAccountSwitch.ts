import type { Provider } from "@/types";

/** A free CLI changes the account for the provider's next launch.
 * Managed credentials are owned by Work. */
export function switchProviderRowAccount(
  row: { agentId?: string; provider?: Provider | null },
  accountId: string | null,
  setActiveAccount: (provider: Provider, accountId?: string) => void,
): boolean {
  if (row.agentId || !row.provider) return false;
  setActiveAccount(row.provider, accountId ?? undefined);
  return true;
}
