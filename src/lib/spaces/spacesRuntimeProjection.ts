import type {
	RecoveryHold,
	RecoveryLimitReached,
} from "@/lib/agents/accountRecoveryContract";
import type { AgentReadMarks, AgentTurns } from "@/lib/agents/agentReadMarks";
import { shallow } from "zustand/shallow";
import type {
	AgentDisplayState,
	RestingAfterFailure,
} from "@/lib/agents/agentStateModel";
import type { SessionRuntimeStoreSlice } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";

export type SpacesRuntimeRecords = Pick<
	SessionRuntimeStoreSlice,
	| "agentActivity"
	| "sessionAgentRuntimeState"
	| "sessionAgentRuntimeObservers"
	| "sessionCwd"
	| "sessionTitle"
	| "sessionAgent"
	| "sessionActivity"
>;

type AttentionRecords = {
	displayStates: Record<string, AgentDisplayState>;
	episodes: Record<string, number>;
	turns: Record<string, AgentTurns>;
	readMarks: Record<string, AgentReadMarks>;
	watchedFinishes: Record<string, string>;
	recoveryWaits: Record<string, number>;
	recoveryHeld: Record<string, RecoveryHold>;
	recoveryLimits: Record<string, RecoveryLimitReached>;
	switchingAccount: Record<string, true>;
	restingSince: Record<string, number>;
	restingAfterFailure: Record<string, RestingAfterFailure>;
	waitsForLead: Record<string, true>;
};

/** Each store remains authoritative. Keep one projection of its referenced
 * records, and skip reading entries when an immutable source is unchanged. */
function createScopedRecordsSelector<
	Records extends {
		[Key in keyof Records]: Readonly<Record<string, unknown>>;
	},
>(scope: { [Key in keyof Records]: readonly string[] }) {
	const fields = Object.keys(scope) as (keyof Records)[];
	const sources: Partial<Records> = {};
	let projection = Object.fromEntries(
		fields.map((field) => [field, {}]),
	) as Records;
	return (state: Records): Records => {
		let next = projection;
		for (const field of fields) {
			const record = state[field];
			if (sources[field] === record) continue;
			const entries = Object.fromEntries(
				scope[field]
					.filter(
						(id) => Object.getOwnPropertyDescriptor(record, id) !== undefined,
					)
					.map((id) => [id, record[id]]),
			) as Records[typeof field];
			if (!shallow(projection[field], entries)) {
				if (next === projection) next = { ...projection };
				next[field] = entries;
			}
			sources[field] = record;
		}
		projection = next;
		return projection;
	};
}

export function createSpacesRuntimeSelector(
	sessionIds: readonly string[],
	agentIds: readonly string[],
) {
	return createScopedRecordsSelector<SpacesRuntimeRecords>({
		agentActivity: agentIds,
		sessionAgentRuntimeState: sessionIds,
		sessionAgentRuntimeObservers: sessionIds,
		sessionCwd: sessionIds,
		sessionTitle: sessionIds,
		sessionAgent: sessionIds,
		sessionActivity: sessionIds,
	});
}

export function createSpacesAttentionSelector(agentIds: readonly string[]) {
	return createScopedRecordsSelector<AttentionRecords>({
		displayStates: agentIds,
		episodes: agentIds,
		turns: agentIds,
		readMarks: agentIds,
		watchedFinishes: agentIds,
		recoveryWaits: agentIds,
		recoveryHeld: agentIds,
		recoveryLimits: agentIds,
		switchingAccount: agentIds,
		restingSince: agentIds,
		restingAfterFailure: agentIds,
		waitsForLead: agentIds,
	});
}
