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
 * The app accounts no Agent ran on through Dure yet, by each provider's
 * registry `snapshots`. An account the backend never registered launched no
 * Agent there. A provider without a snapshot, or whose backend does not say,
 * names none.
 */
export function accountsWithoutAgentRuns(
	snapshots: readonly {
		providerId: string;
		agentRan: readonly RecoveryProfile[] | null;
	}[],
	accounts: readonly Pick<AccountProfile, "id" | "provider">[],
): ReadonlySet<string> {
	return new Set(
		snapshots.flatMap(({ providerId, agentRan }) => {
			const ran = agentRanAccountIds(agentRan);
			if (!ran) return [];
			return accounts
				.filter((account) => account.provider === providerId)
				.map((account) => account.id)
				.filter((id) => !ran.has(id));
		}),
	);
}
