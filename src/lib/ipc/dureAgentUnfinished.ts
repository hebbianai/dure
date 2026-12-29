// Unfinished-agent observations and dismissals as each backend holds them
// (#4859). The backend is the single owner of both the structural reading and
// the person's "It's fine as it is" dismissal; clients subscribe to change
// announcements and re-read bounded batches.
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
import { asRecord } from "@/lib/payloadGuards";

const CAPABILITY = "agent_unfinished.v1";
/** The most Agents one read names; the backend refuses more. */
export const AGENT_UNFINISHED_BATCH = 128;

export type AgentUnfinishedTriggerV1 = "ended" | "rested" | "stopped";
export type AgentUnfinishedCauseV1 = "error" | "cut_off" | "no_completed_turn";

export interface AgentUnfinishedWorktreeV1 {
	readonly uncommittedFiles: number;
	readonly unpushedCommits: number;
	readonly branch?: string;
}

export interface AgentUnfinishedV1 {
	readonly agentId: string;
	readonly episode: string;
	readonly trigger: AgentUnfinishedTriggerV1;
	readonly cause?: AgentUnfinishedCauseV1;
	readonly worktree?: AgentUnfinishedWorktreeV1;
	readonly lastSentence?: string;
	readonly observedAtMs: number;
}

const TRIGGERS: ReadonlySet<string> = new Set(["ended", "rested", "stopped"]);
const CAUSES: ReadonlySet<string> = new Set([
	"error",
	"cut_off",
	"no_completed_turn",
]);

/** The backend predates unfinished-agent detection: degrade quietly. */
export function agentUnfinishedUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, CAPABILITY);
}

/** Terminal refusal for an unknown or removed agent. */
export function agentUnfinishedRefused(error: unknown): boolean {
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
		invalidResponseCode: "agent_unfinished_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_unfinished_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_unfinished_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		// Not a refusal: agent_unfinished_response_invalid
		"agent_unfinished_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

function isNonNegativeInt(value: unknown): value is number {
	return typeof value === "number" && Number.isInteger(value) && value >= 0;
}

/** Tolerant forward-compatible parser for `AgentUnfinishedWorktreeV1`:
 * ignores unknown future fields while distinguishing clean zero-count objects
 * (`{ ok: true, value: undefined }`) from malformed payloads (`{ ok: false }`). */
function parseWorktree(
	value: unknown,
): { ok: true; value?: AgentUnfinishedWorktreeV1 } | { ok: false } {
	if (value === undefined || value === null) return { ok: true };
	const doc = asRecord(value);
	if (
		!doc ||
		!isNonNegativeInt(doc.uncommittedFiles) ||
		!isNonNegativeInt(doc.unpushedCommits)
	) {
		return { ok: false };
	}
	if (
		doc.branch !== undefined &&
		doc.branch !== null &&
		typeof doc.branch !== "string"
	) {
		return { ok: false };
	}
	if (doc.uncommittedFiles === 0 && doc.unpushedCommits === 0) {
		return { ok: true };
	}
	return {
		ok: true,
		value: {
			uncommittedFiles: doc.uncommittedFiles,
			unpushedCommits: doc.unpushedCommits,
			...(typeof doc.branch === "string" && doc.branch.length > 0
				? { branch: doc.branch }
				: {}),
		},
	};
}

/** Tolerant forward-compatible parser for `AgentUnfinishedV1`. */
function parseEntry(
	value: unknown,
	requested: ReadonlySet<string>,
): AgentUnfinishedV1 | undefined {
	const doc = asRecord(value);
	if (!doc) return undefined;
	if (
		typeof doc.agentId !== "string" ||
		!requested.has(doc.agentId) ||
		typeof doc.episode !== "string" ||
		doc.episode.length === 0 ||
		typeof doc.trigger !== "string" ||
		!TRIGGERS.has(doc.trigger) ||
		typeof doc.observedAtMs !== "number" ||
		!Number.isFinite(doc.observedAtMs)
	) {
		return undefined;
	}
	let cause: AgentUnfinishedCauseV1 | undefined;
	if (doc.cause !== undefined && doc.cause !== null) {
		if (typeof doc.cause !== "string") return undefined;
		if (CAUSES.has(doc.cause)) cause = doc.cause as AgentUnfinishedCauseV1;
	}
	let worktree: AgentUnfinishedWorktreeV1 | undefined;
	if (doc.worktree !== undefined && doc.worktree !== null) {
		const parsed = parseWorktree(doc.worktree);
		if (!parsed.ok) return undefined;
		worktree = parsed.value;
	}
	let lastSentence: string | undefined;
	if (doc.lastSentence !== undefined && doc.lastSentence !== null) {
		if (typeof doc.lastSentence !== "string") return undefined;
		const trimmed = doc.lastSentence.trim();
		if (trimmed.length > 0) lastSentence = trimmed;
	}
	return {
		agentId: doc.agentId,
		episode: doc.episode,
		trigger: doc.trigger as AgentUnfinishedTriggerV1,
		...(cause ? { cause } : {}),
		...(worktree ? { worktree } : {}),
		...(lastSentence ? { lastSentence } : {}),
		observedAtMs: doc.observedAtMs,
	};
}

/** Reads current unfinished-agent notices for `agentIds` from `profileId`.
 * Agents that are finished, working, excluded, or dismissed are omitted. */
export async function readAgentUnfinished(
	profileId: string,
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<ReadonlyMap<string, AgentUnfinishedV1>> {
	const { result } = await requester(profileId, invokeCommand)(
		"agent_unfinished.list",
		{ schemaVersion: 1, agentIds: [...agentIds] },
		{ kind: "complete_selected_snapshot" },
	);
	if (result.schemaVersion !== 1 || !Array.isArray(result.unfinished)) {
		throw invalidResponse();
	}
	const requested = new Set(agentIds);
	const items = new Map<string, AgentUnfinishedV1>();
	for (const raw of result.unfinished) {
		const entry = parseEntry(raw, requested);
		// Skip entries this client cannot parse (e.g. a newer backend's trigger)
		// instead of dropping every notice from that backend.
		if (!entry || items.has(entry.agentId)) continue;
		items.set(entry.agentId, entry);
	}
	return items;
}

/** Persists a dismissal ("It's fine as it is") for one `(agentId, episode)`
 * on `profileId`. Resolves to whether the backend recorded a new dismissal. */
export async function dismissAgentUnfinished(
	profileId: string,
	agentId: string,
	episode: string,
	invokeCommand?: DureBackendInvoke,
): Promise<boolean> {
	const { result } = await requester(profileId, invokeCommand)(
		"agent_unfinished.dismiss",
		{ schemaVersion: 1, agentId, episode },
	);
	if (result.schemaVersion !== 1 || typeof result.changed !== "boolean") {
		throw invalidResponse();
	}
	return result.changed;
}

const AGENT_UNFINISHED_CHANGES = {
	operation: "agent_unfinished.changes.subscribe",
	capability: CAPABILITY,
	topic: "agent_unfinished.changes",
	subscriptionPrefix: "agent-unfinished-changes",
	invalidResponseCode: "agent_unfinished_changes_response_invalid",
	invalidResponseMessage: "ipc.dureRun.invalidResponse",
	requestFailedCode: "agent_unfinished_changes_transport_failed",
	requestFailedMessage: "ipc.dureRun.requestFailed",
} as const;

/** Subscribe to unfinished-agent change announcements on one backend profile.
 * Resolves to `null` when that backend predates `agent_unfinished.v1`. */
export function subscribeDureAgentUnfinishedChanges(
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(
		AGENT_UNFINISHED_CHANGES,
		profileId,
		onEvent,
		options,
	);
}
