// Whether the person muted each Agent, as its backend holds it (#2247). The last
// write holds, and the backend announces each Agent it changed for, so a window
// or a computer that did not change it reads it again.
import { t } from "@/lib/i18n";
import {
	type DureAgentChangeEventV1,
	subscribeDureAgentChanges,
} from "@/lib/ipc/dureAgentChanges";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type {
	DureBackendFeedOptionsV1,
	DureBackendFeedSubscriptionV1,
} from "@/lib/ipc/dureBackendFeed";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const CAPABILITY = "agent_mute.v1";
/** The most Agents one read names; the backend refuses more. */
export const AGENT_MUTE_BATCH = 128;

export interface AgentMuteV1 {
	readonly agentId: string;
	readonly muted: boolean;
}

/** The backend predates mutes: each app keeps its own for its Agents. */
export function agentMuteUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, CAPABILITY);
}

/** The backend does not know the Agent, or removed it: it holds no mute of it,
 * and asking again fails the same way. */
export function agentMuteRefused(error: unknown): boolean {
	return (
		error instanceof DureBackendRequestError &&
		error.failure.kind === "operation" &&
		error.failure.disposition === "terminal"
	);
}

function requester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_mute_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_mute_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_mute_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"agent_mute_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** One mute as the backend words it, for one of `requested`; anything else is
 * not one. */
function parseMute(
	value: unknown,
	requested: ReadonlySet<string>,
): AgentMuteV1 | undefined {
	const mute = asRecord(value);
	return mute &&
		hasOnlyKeys(mute, ["agentId", "muted"]) &&
		typeof mute.agentId === "string" &&
		requested.has(mute.agentId) &&
		typeof mute.muted === "boolean"
		? { agentId: mute.agentId, muted: mute.muted }
		: undefined;
}

/** Which of these Agents are muted, by Agent id. One nobody set it for on that
 * backend is not named. */
export async function readAgentMutes(
	profileId: string,
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<ReadonlyMap<string, boolean>> {
	const { result } = await requester(profileId, invokeCommand)(
		"agent_mute.list",
		{ schemaVersion: 1, agentIds: [...agentIds] },
		{ kind: "complete_selected_snapshot" },
	);
	if (result.schemaVersion !== 1 || !Array.isArray(result.mutes)) throw invalidResponse();
	const requested = new Set(agentIds);
	const mutes = new Map<string, boolean>();
	for (const entry of result.mutes) {
		const mute = parseMute(entry, requested);
		if (!mute || mutes.has(mute.agentId)) throw invalidResponse();
		mutes.set(mute.agentId, mute.muted);
	}
	return mutes;
}

/** Sets one Agent's mute. An `initial` one, which this app kept from before,
 * counts only where nobody has set it on the backend. Resolves to whether the
 * Agent is muted there now. */
export async function setAgentMute(
	profileId: string,
	{ agentId, muted }: AgentMuteV1,
	{ initial = false }: { initial?: boolean } = {},
	invokeCommand?: DureBackendInvoke,
): Promise<boolean> {
	const { result } = await requester(profileId, invokeCommand)("agent_mute.set", {
		schemaVersion: 1,
		agentId,
		muted,
		...(initial && { initial }),
	});
	const held = parseMute(result.mute, new Set([agentId]));
	if (result.schemaVersion !== 1 || typeof result.changed !== "boolean" || !held)
		throw invalidResponse();
	return held.muted;
}

const AGENT_MUTE_CHANGES = {
	operation: "agent_mute.changes.subscribe",
	capability: CAPABILITY,
	topic: "agent_mute.changes",
	subscriptionPrefix: "agent-mute-changes",
	invalidResponseCode: "agent_mute_changes_response_invalid",
	invalidResponseMessage: "ipc.dureRun.invalidResponse",
	requestFailedCode: "agent_mute_changes_transport_failed",
	requestFailedMessage: "ipc.dureRun.requestFailed",
} as const;

/** Subscribe to the mute changes of one backend profile. Resolves to `null`
 * when that backend predates mutes. */
export function subscribeDureAgentMuteChanges(
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(AGENT_MUTE_CHANGES, profileId, onEvent, options);
}
