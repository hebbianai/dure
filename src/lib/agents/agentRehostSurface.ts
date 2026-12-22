import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import type { AgentUpdateRow } from "@/lib/agents/agentUpdateRun";
import { agentUpdatePaneText } from "@/lib/agents/agentUpdateText";
import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";

const MAX_VERSION_CHARS = 64;
const MAX_ROW_TEXT_CHARS = 512;

/** The composer's pre-update Host rehost strip as the source pane computes it
 * and its large window mirrors over the pane channel. */
export interface NativeAgentRehostPresentationV1 {
	readonly refreshing: boolean;
	readonly offerVersion: string | null;
	readonly rowText: string | null;
	readonly refused: boolean;
}

export type NativeAgentRehostCommand = { readonly kind: "update" };

export interface NativeAgentRehostSurface {
	readonly presentation: NativeAgentRehostPresentationV1;
	run(command: NativeAgentRehostCommand): Promise<void>;
}

/** One computation shared by the in-window strip and the source pane's
 * publication to a large window. */
export function buildNativeAgentRehostPresentation(input: {
	readonly refreshing: boolean;
	readonly offer?: AgentUpdateCandidate;
	readonly held?: AgentUpdateRow;
	readonly refused?: AgentUpdateRow;
	readonly stoppedAt?: string;
}): NativeAgentRehostPresentationV1 {
	const row = input.held ?? input.refused;
	const rowText = row
		? agentUpdatePaneText(
				row.state,
				{ from: row.fromVersion, to: row.toVersion },
				input.stoppedAt,
			)
		: null;
	return {
		refreshing: input.refreshing,
		offerVersion: input.offer?.toVersion ?? null,
		rowText,
		refused: input.refused !== undefined,
	};
}

function boundedNullableString(
	value: unknown,
	maxChars: number,
): string | null | undefined {
	if (value === null) return null;
	return boundedNonEmptyString(value, maxChars) ? value : undefined;
}

export function parseNativeAgentRehostPresentation(
	value: unknown,
): NativeAgentRehostPresentationV1 | undefined {
	if (!isRecord(value)) return undefined;
	if (
		typeof value.refreshing !== "boolean" ||
		typeof value.refused !== "boolean"
	) {
		return undefined;
	}
	const offerVersion = boundedNullableString(
		value.offerVersion,
		MAX_VERSION_CHARS,
	);
	const rowText = boundedNullableString(value.rowText, MAX_ROW_TEXT_CHARS);
	if (offerVersion === undefined || rowText === undefined) return undefined;
	return {
		refreshing: value.refreshing,
		offerVersion,
		rowText,
		refused: value.refused,
	};
}

export function parseNativeAgentRehostCommand(
	value: unknown,
): NativeAgentRehostCommand | undefined {
	return isRecord(value) && value.kind === "update"
		? { kind: "update" }
		: undefined;
}
