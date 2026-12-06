import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import type { AccountProfile } from "@/types";

/**
 * The app accounts no Agent ran on through Dure yet, by the backend's own
 * records: `agentRan` lists every registered login an Agent ran on, under
 * each ID registered for it. An account the backend never registered launched
 * no Agent there. A backend that predates the list (null) names none: not
 * knowing is not "never".
 */
export function accountsWithoutAgentRuns(
	agentRan: readonly RecoveryProfile[] | null,
	accounts: readonly Pick<AccountProfile, "id">[],
): string[] {
	if (!agentRan) return [];
	const ran = new Set(agentRan.map((profile) => profile.referenceId));
	return accounts.map((account) => account.id).filter((id) => !ran.has(id));
}
