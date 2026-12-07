import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import type { AccountProfile } from "@/types";

/**
 * The app account IDs an Agent ran on through Dure, by the backend's own
 * records: `agentRan` lists every registered login an Agent ran on, under
 * each ID registered for it, and the app registers each account under its
 * own ID. A backend that predates the list (null) says nothing: not knowing
 * is not "never".
 */
export function agentRanAccountIds(
	agentRan: readonly RecoveryProfile[] | null,
): ReadonlySet<string> | null {
	return agentRan && new Set(agentRan.map((profile) => profile.referenceId));
}

/**
 * The app accounts no Agent ran on through Dure yet. An account the backend
 * never registered launched no Agent there. A backend that does not say
 * names none.
 */
export function accountsWithoutAgentRuns(
	agentRan: readonly RecoveryProfile[] | null,
	accounts: readonly Pick<AccountProfile, "id">[],
): string[] {
	const ran = agentRanAccountIds(agentRan);
	if (!ran) return [];
	return accounts.map((account) => account.id).filter((id) => !ran.has(id));
}
