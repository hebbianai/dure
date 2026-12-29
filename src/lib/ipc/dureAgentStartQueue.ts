import { t } from "@/lib/i18n";
import {
	asNonEmptyString,
	asRecord,
	nonEmptyString,
	nonNegativeInteger,
	positiveInteger,
} from "@/lib/payloadGuards";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

const AGENT_START_QUEUE_CAPABILITY = "agent_spawn.queue.v1";
export const WORKING_AGENTS_MIN_LIMIT = 1;
export const WORKING_AGENTS_MAX_LIMIT = 32;

type QueuedStartSource = "desktop_or_cli" | "phone";

export type QueuedStartWaitReason =
	| {
			readonly kind: "computer_busy";
			readonly workingAgents: number;
			readonly maxWorking: number;
			readonly loadCritical: boolean;
			readonly memoryCritical: boolean;
	  }
	| {
			readonly kind: "usage_limit";
			readonly providerId: string | null;
			readonly accountName: string | null;
			readonly resetsAtMs: number | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "sign_in_required";
			readonly providerId: string | null;
			readonly accountName: string | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "account_removed";
			readonly providerId: string;
			readonly accountName: string | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "permission_removed";
			readonly providerId: string;
	  }
	| {
			readonly kind: "model_unavailable";
			readonly providerId: string;
			readonly model: string | null;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "folder_unavailable";
			readonly trustRequired: boolean;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "start_blocked";
			readonly code: string;
			readonly fromLaunch: boolean;
	  }
	| {
			readonly kind: "unknown";
	  };

export interface ComputerRoom {
	readonly workingAgents: number;
	readonly maxWorking: number;
	readonly configuredMaxWorking: number | null;
	readonly autoMaxWorking: number;
	readonly loadLevel: string;
	readonly memoryLevel: string;
}

export interface QueuedStartRestore {
	readonly start: Readonly<Record<string, unknown>>;
	readonly issue?: string;
	readonly permissionInherited: boolean;
	readonly source: QueuedStartSource;
	readonly notify: string | null;
	readonly noRecovery: boolean;
	readonly ephemeral: boolean;
}

export interface QueuedStartSummary {
	readonly queueId: string;
	readonly idempotencyKey: string;
	readonly position: number;
	readonly title: string;
	readonly projectName: string | null;
	readonly providerId: string | null;
	readonly accountName: string | null;
	readonly model: string | null;
	readonly effort: string | null;
	readonly permissionMode: string | null;
	readonly notePreview: string;
	readonly createdAtMs: number;
	readonly updatedAtMs: number;
	readonly waitReason: QueuedStartWaitReason | null;
	readonly canStartNow: boolean;
	readonly unreadable: boolean;
}

export interface QueuedStartDetail extends QueuedStartSummary {
	readonly note: string;
	readonly restore: QueuedStartRestore | null;
}

export interface QueuedStartListSnapshot {
	readonly items: readonly QueuedStartSummary[];
	readonly room: ComputerRoom;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface QueuedStartDetailSnapshot {
	readonly item: QueuedStartDetail;
	readonly room: ComputerRoom;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface QueuedStartLimitSnapshot {
	readonly room: ComputerRoom;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export type QueuedStartEnqueueOutcome =
	| {
			readonly kind: "queued";
			readonly item: QueuedStartSummary;
			readonly room: ComputerRoom;
			readonly routeAuthority: DureBackendRouteAuthorityV1;
	  }
	| {
			readonly kind: "already_started";
			readonly queueId: string;
			readonly agentId: string;
			readonly operationId: string;
			readonly routeAuthority: DureBackendRouteAuthorityV1;
	  };

export interface QueuedStartStartNowOutcome {
	readonly queueId: string;
	readonly alreadyStarted: boolean;
	readonly started?: Readonly<Record<string, unknown>>;
	readonly agentId?: string;
	readonly operationId?: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface QueuedStartReorderOutcome {
	readonly queueId: string;
	readonly position: number;
	readonly items: readonly QueuedStartSummary[];
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface QueuedStartRemoveOutcome {
	readonly queueId: string;
	readonly removed: QueuedStartSummary;
	readonly restore: QueuedStartRestore | null;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface EnqueueAgentStartInput {
	readonly idempotencyKey: string;
	readonly start: Readonly<Record<string, unknown>>;
	readonly issue?: string;
	readonly permissionInherited?: boolean;
	readonly source?: QueuedStartSource;
	readonly notify?: string | null;
	readonly noRecovery?: boolean;
	readonly ephemeral?: boolean;
}

function predatesAgentStartQueue(error: unknown): boolean {
	return (
		dureBackendCapabilityMissing(error, AGENT_START_QUEUE_CAPABILITY) ||
		(error instanceof DureBackendRequestError &&
			(error.code === "backend_operation_unsupported" ||
				error.code === "backend_transport_operation_not_listed"))
	);
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		// Not a refusal: agent_start_queue_response_invalid
		"agent_start_queue_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

function createRequester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_start_queue_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_start_queue_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_start_queue_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function nullableString(value: unknown): string | null {
	return typeof value === "string" ? value : null;
}

function nullableInteger(value: unknown): number | null {
	return typeof value === "number" && Number.isSafeInteger(value) ? value : null;
}

export function parseQueuedStartWaitReason(
	raw: unknown,
): QueuedStartWaitReason | null {
	if (raw === null || raw === undefined) return null;
	const value = asRecord(raw);
	if (!value || typeof value.kind !== "string") return { kind: "unknown" };
	switch (value.kind) {
		case "computer_busy":
			if (
				!nonNegativeInteger(value.workingAgents) ||
				!positiveInteger(value.maxWorking)
			) {
				return { kind: "unknown" };
			}
			return {
				kind: "computer_busy",
				workingAgents: value.workingAgents,
				maxWorking: value.maxWorking,
				loadCritical: value.loadCritical === true,
				memoryCritical: value.memoryCritical === true,
			};
		case "usage_limit":
			return {
				kind: "usage_limit",
				providerId: nullableString(value.providerId),
				accountName: nullableString(value.accountName),
				resetsAtMs: nullableInteger(value.resetsAtMs),
				fromLaunch: value.fromLaunch === true,
			};
		case "sign_in_required":
			return {
				kind: "sign_in_required",
				providerId: nullableString(value.providerId),
				accountName: nullableString(value.accountName),
				fromLaunch: value.fromLaunch === true,
			};
		case "account_removed":
			return nonEmptyString(value.providerId)
				? {
						kind: "account_removed",
						providerId: value.providerId,
						accountName: nullableString(value.accountName),
						fromLaunch: value.fromLaunch === true,
					}
				: { kind: "unknown" };
		case "permission_removed":
			return nonEmptyString(value.providerId)
				? { kind: "permission_removed", providerId: value.providerId }
				: { kind: "unknown" };
		case "model_unavailable":
			return nonEmptyString(value.providerId)
				? {
						kind: "model_unavailable",
						providerId: value.providerId,
						model: nullableString(value.model),
						fromLaunch: value.fromLaunch === true,
					}
				: { kind: "unknown" };
		case "folder_unavailable":
			return {
				kind: "folder_unavailable",
				trustRequired: value.trustRequired === true,
				fromLaunch: value.fromLaunch === true,
			};
		case "start_blocked":
			return nonEmptyString(value.code)
				? {
						kind: "start_blocked",
						code: value.code,
						fromLaunch: value.fromLaunch === true,
					}
				: { kind: "unknown" };
		default:
			return { kind: "unknown" };
	}
}

function parseComputerRoom(raw: unknown): ComputerRoom {
	const value = asRecord(raw);
	if (!value) throw invalidResponse();
	const {
		workingAgents,
		maxWorking,
		configuredMaxWorking,
		autoMaxWorking,
		loadLevel,
		memoryLevel,
	} = value;
	const configured =
		configuredMaxWorking === null || configuredMaxWorking === undefined
			? null
			: positiveInteger(configuredMaxWorking) &&
					configuredMaxWorking <= WORKING_AGENTS_MAX_LIMIT
				? configuredMaxWorking
				: undefined;
	if (
		!nonNegativeInteger(workingAgents) ||
		!positiveInteger(maxWorking) ||
		configured === undefined ||
		!positiveInteger(autoMaxWorking) ||
		typeof loadLevel !== "string" ||
		typeof memoryLevel !== "string"
	) {
		throw invalidResponse();
	}
	return {
		workingAgents,
		maxWorking,
		configuredMaxWorking: configured,
		autoMaxWorking,
		loadLevel,
		memoryLevel,
	};
}

function parseRestore(raw: unknown): QueuedStartRestore | null {
	if (raw === null || raw === undefined) return null;
	const value = asRecord(raw);
	const start = asRecord(value?.start);
	if (!value || !start) return null;
	return {
		start,
		...(nonEmptyString(value.issue) ? { issue: value.issue } : {}),
		permissionInherited: value.permissionInherited === true,
		source: value.source === "phone" ? "phone" : "desktop_or_cli",
		notify: asNonEmptyString(value.notify) ?? null,
		noRecovery: value.noRecovery === true,
		ephemeral: value.ephemeral === true,
	};
}

function parseSummary(raw: unknown): QueuedStartSummary {
	const value = asRecord(raw);
	if (
		!value ||
		!nonEmptyString(value.queueId) ||
		!nonEmptyString(value.idempotencyKey) ||
		!nonNegativeInteger(value.position) ||
		typeof value.title !== "string" ||
		typeof value.notePreview !== "string" ||
		!nonNegativeInteger(value.createdAtMs) ||
		!nonNegativeInteger(value.updatedAtMs) ||
		typeof value.canStartNow !== "boolean"
	) {
		throw invalidResponse();
	}
	return {
		queueId: value.queueId,
		idempotencyKey: value.idempotencyKey,
		position: value.position,
		title: value.title,
		projectName: nullableString(value.projectName),
		providerId: nullableString(value.providerId),
		accountName: nullableString(value.accountName),
		model: nullableString(value.model),
		effort: nullableString(value.effort),
		permissionMode: nullableString(value.permissionMode),
		notePreview: value.notePreview,
		createdAtMs: value.createdAtMs,
		updatedAtMs: value.updatedAtMs,
		waitReason: parseQueuedStartWaitReason(value.waitReason),
		canStartNow: value.canStartNow,
		unreadable: value.unreadable === true,
	};
}

function parseDetail(raw: unknown): QueuedStartDetail {
	const summary = parseSummary(raw);
	const value = asRecord(raw);
	if (!value || typeof value.note !== "string") throw invalidResponse();
	return {
		...summary,
		note: value.note,
		restore: parseRestore(value.restore),
	};
}

function authorityMode(routeAuthority?: DureBackendRouteAuthorityV1) {
	return routeAuthority
		? ({ kind: "exact", authority: routeAuthority } as const)
		: ({ kind: "complete_selected_snapshot" } as const);
}

/** Lists waiting new-agent starts and computer room on `profileId`.
 * Returns `undefined` when the backend predates `agent_spawn.queue.v1`. */
export async function listQueuedAgentStarts(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartListSnapshot | undefined> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.list",
		{ schemaVersion: 1 },
		{ kind: "complete_selected_snapshot" },
	).catch((error: unknown) => {
		if (predatesAgentStartQueue(error)) return undefined;
		throw error;
	});
	if (!response) return undefined;
	if (response.result.schemaVersion !== 1 || !Array.isArray(response.result.items)) {
		throw invalidResponse();
	}
	return {
		items: response.result.items.map(parseSummary),
		room: parseComputerRoom(response.result.room),
		routeAuthority: response.routeAuthority,
	};
}

/** Reads full detail (including full prompt and restore payload) for one queued item.
 * Returns `undefined` when the backend predates `agent_spawn.queue.v1`. */
export async function getQueuedAgentStart(
	profileId: string,
	queueId: string,
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartDetailSnapshot | undefined> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.get",
		{ schemaVersion: 1, queueId },
		authorityMode(routeAuthority),
	).catch((error: unknown) => {
		if (predatesAgentStartQueue(error)) return undefined;
		throw error;
	});
	if (!response) return undefined;
	if (response.result.schemaVersion !== 1) throw invalidResponse();
	return {
		item: parseDetail(response.result.item),
		room: parseComputerRoom(response.result.room),
		routeAuthority: response.routeAuthority,
	};
}

/** Enqueues a prepared new-agent start so it launches when room opens. */
export async function enqueueAgentStart(
	profileId: string,
	input: EnqueueAgentStartInput,
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartEnqueueOutcome> {
	const request = createRequester(profileId, invokeCommand);
	const body: Record<string, unknown> = {
		schemaVersion: 1,
		idempotencyKey: input.idempotencyKey,
		start: input.start,
		...(input.issue ? { issue: input.issue } : {}),
		...(input.permissionInherited ? { permissionInherited: true } : {}),
		source: input.source ?? "desktop_or_cli",
		...(input.notify ? { notify: input.notify } : {}),
		...(input.noRecovery ? { noRecovery: true } : {}),
		...(input.ephemeral ? { ephemeral: true } : {}),
	};
	const response = await request(
		"agent_spawn.queue.enqueue",
		body,
		authorityMode(routeAuthority),
	);
	if (response.result.schemaVersion !== 1) throw invalidResponse();
	if (response.result.alreadyStarted === true) {
		if (
			!nonEmptyString(response.result.queueId) ||
			!nonEmptyString(response.result.agentId) ||
			!nonEmptyString(response.result.operationId)
		) {
			throw invalidResponse();
		}
		return {
			kind: "already_started",
			queueId: response.result.queueId,
			agentId: response.result.agentId,
			operationId: response.result.operationId,
			routeAuthority: response.routeAuthority,
		};
	}
	return {
		kind: "queued",
		item: parseSummary(response.result.item),
		room: parseComputerRoom(response.result.room),
		routeAuthority: response.routeAuthority,
	};
}

/** Starts a queued item immediately, bypassing computer busy wait when login/settings allow. */
export async function startQueuedAgentNow(
	profileId: string,
	queueId: string,
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartStartNowOutcome> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.start_now",
		{ schemaVersion: 1, queueId },
		authorityMode(routeAuthority),
	);
	if (
		response.result.schemaVersion !== 1 ||
		!nonEmptyString(response.result.queueId)
	) {
		throw invalidResponse();
	}
	return {
		queueId: response.result.queueId,
		alreadyStarted: response.result.alreadyStarted === true,
		started: asRecord(response.result.started),
		agentId: asNonEmptyString(response.result.agentId),
		operationId: asNonEmptyString(response.result.operationId),
		routeAuthority: response.routeAuthority,
	};
}

/** Moves a queued item one slot earlier (`up`) or to the front (`first`). */
export async function reorderQueuedAgentStart(
	profileId: string,
	queueId: string,
	move: "up" | "first",
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartReorderOutcome> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.reorder",
		{ schemaVersion: 1, queueId, move },
		authorityMode(routeAuthority),
	);
	if (
		response.result.schemaVersion !== 1 ||
		!nonEmptyString(response.result.queueId) ||
		!positiveInteger(response.result.position) ||
		!Array.isArray(response.result.items)
	) {
		throw invalidResponse();
	}
	return {
		queueId: response.result.queueId,
		position: response.result.position,
		items: response.result.items.map(parseSummary),
		routeAuthority: response.routeAuthority,
	};
}

/** Removes a queued item and returns its restore payload for Undo when readable. */
export async function removeQueuedAgentStart(
	profileId: string,
	queueId: string,
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartRemoveOutcome> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.remove",
		{ schemaVersion: 1, queueId },
		authorityMode(routeAuthority),
	);
	if (
		response.result.schemaVersion !== 1 ||
		!nonEmptyString(response.result.queueId)
	) {
		throw invalidResponse();
	}
	return {
		queueId: response.result.queueId,
		removed: parseSummary(response.result.removed),
		restore: parseRestore(response.result.restore),
		routeAuthority: response.routeAuthority,
	};
}

/** Reads the backend's working-agents limit and current computer room.
 * Returns `undefined` when the backend predates `agent_spawn.queue.v1`. */
export async function readWorkingAgentsLimit(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartLimitSnapshot | undefined> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.limit.get",
		{ schemaVersion: 1 },
		{ kind: "complete_selected_snapshot" },
	).catch((error: unknown) => {
		if (predatesAgentStartQueue(error)) return undefined;
		throw error;
	});
	if (!response) return undefined;
	if (response.result.schemaVersion !== 1) throw invalidResponse();
	return {
		room: parseComputerRoom(response.result.room),
		routeAuthority: response.routeAuthority,
	};
}

/** Sets or clears (`null` for Auto) the backend's working-agents limit (`1..=32`). */
export async function setWorkingAgentsLimit(
	profileId: string,
	maxWorking: number | null,
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<QueuedStartLimitSnapshot> {
	const bounded =
		maxWorking === null
			? null
			: Math.min(
					WORKING_AGENTS_MAX_LIMIT,
					Math.max(WORKING_AGENTS_MIN_LIMIT, Math.trunc(maxWorking)),
				);
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"agent_spawn.queue.limit.set",
		{ schemaVersion: 1, maxWorking: bounded },
		authorityMode(routeAuthority),
	);
	if (response.result.schemaVersion !== 1) throw invalidResponse();
	return {
		room: parseComputerRoom(response.result.room),
		routeAuthority: response.routeAuthority,
	};
}
