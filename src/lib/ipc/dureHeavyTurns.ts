import { t } from "@/lib/i18n";
import { asRecord, nonNegativeInteger, positiveInteger } from "@/lib/payloadGuards";
import {
	HEAVY_TURN_MAX_LIMIT,
	HEAVY_TURN_MIN_LIMIT,
	type HeavyTurnWait,
	heavyTurnProgramName,
} from "@/lib/work/heavyTurnWait";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

const HEAVY_TURN_CAPABILITY = "heavy_turn.v1";

export interface HeavyTurnStatus {
	readonly limit: number;
	readonly defaultLimit: number;
	readonly configuredLimit: number | null;
	readonly hostBusy: boolean;
	readonly loadLevel: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface HeavyTurnSnapshot extends HeavyTurnStatus {
	/** Privacy-safe per-agent wait summaries: only executable base name, count
	 * ahead, and queue timestamp leave this IPC boundary. */
	readonly waitingByAgent: Readonly<Record<string, HeavyTurnWait>>;
}

function predatesHeavyTurn(error: unknown): boolean {
	return (
		dureBackendCapabilityMissing(error, HEAVY_TURN_CAPABILITY) ||
		(error instanceof DureBackendRequestError && error.code === "backend_operation_unsupported")
	);
}

function createRequester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "heavy_turn_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "heavy_turn_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "heavy_turn_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function parseStatus(
	result: Record<string, unknown>,
	routeAuthority: DureBackendRouteAuthorityV1,
): HeavyTurnStatus {
	const { limit, defaultLimit, configuredLimit, hostBusy, loadLevel } = result;
	const configured =
		configuredLimit === null || configuredLimit === undefined
			? null
			: positiveInteger(configuredLimit) && configuredLimit <= HEAVY_TURN_MAX_LIMIT
				? configuredLimit
				: undefined;
	if (
		!positiveInteger(limit) ||
		!positiveInteger(defaultLimit) ||
		configured === undefined ||
		typeof hostBusy !== "boolean" ||
		typeof loadLevel !== "string"
	) {
		throw new DureBackendRequestError(
			"heavy_turn_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	}
	return {
		limit,
		defaultLimit,
		configuredLimit: configured,
		hostBusy,
		loadLevel,
		routeAuthority,
	};
}

/** Reads the backend's heavy-command turn limit and waiting agents.
 * Returns `undefined` when the backend predates `heavy_turn.v1`. Strips all
 * command arguments, paths, and working directories immediately here. */
export async function readHeavyTurns(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<HeavyTurnSnapshot | undefined> {
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"heavy_turn.list",
		{ schemaVersion: 1 },
		{ kind: "complete_selected_snapshot" },
	).catch((error: unknown) => {
		if (predatesHeavyTurn(error)) return undefined;
		throw error;
	});
	if (!response) return undefined;
	const status = parseStatus(response.result, response.routeAuthority);
	const runningCount = Array.isArray(response.result.running) ? response.result.running.length : 0;
	const waiting = Array.isArray(response.result.waiting) ? response.result.waiting : [];
	const waitingByAgent: Record<string, HeavyTurnWait> = {};
	for (let index = 0; index < waiting.length; index += 1) {
		const entry = asRecord(waiting[index]);
		if (
			!entry ||
			typeof entry.agentId !== "string" ||
			!entry.agentId ||
			typeof entry.command !== "string" ||
			!nonNegativeInteger(entry.enqueuedAtMs) ||
			entry.enqueuedAtMs < 1 ||
			waitingByAgent[entry.agentId] !== undefined
		) {
			continue;
		}
		const position = positiveInteger(entry.position) ? entry.position : index + 1;
		const ahead = Math.max(1, runningCount + position - 1);
		const program = heavyTurnProgramName(entry.command);
		waitingByAgent[entry.agentId] = {
			...(program ? { program } : {}),
			ahead,
			sinceMs: entry.enqueuedAtMs,
		};
	}
	return { ...status, waitingByAgent };
}

/** Sets or clears (`null` for Auto) the backend's concurrent heavy-command limit. */
export async function configureHeavyTurnLimit(
	profileId: string,
	limit: number | null,
	routeAuthority?: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<HeavyTurnStatus> {
	const bounded =
		limit === null
			? null
			: Math.min(HEAVY_TURN_MAX_LIMIT, Math.max(HEAVY_TURN_MIN_LIMIT, Math.trunc(limit)));
	const request = createRequester(profileId, invokeCommand);
	const response = await request(
		"heavy_turn.configure",
		{ schemaVersion: 1, limit: bounded },
		routeAuthority
			? { kind: "exact", authority: routeAuthority }
			: { kind: "complete_selected_snapshot" },
	);
	return parseStatus(response.result, response.routeAuthority);
}
