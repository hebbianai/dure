import { t } from "@/lib/i18n";
import { asRecord, positiveInteger } from "@/lib/payloadGuards";
import {
	HEAVY_TURN_MAX_LIMIT,
	HEAVY_TURN_MIN_LIMIT,
	type HeavyTurnWait,
	parseHeavyTurnWait,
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
			// Not a refusal: heavy_turn_response_invalid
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

/** Reads the backend's heavy-command turn limit and privacy-safe per-agent wait
 * summaries. Returns `undefined` when the backend predates `heavy_turn.v1`.
 * Never reads raw command lines or working directories. */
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
	const rawWaits = asRecord(response.result.waitingByAgent);
	const waitingByAgent: Record<string, HeavyTurnWait> = {};
	if (rawWaits) {
		for (const [agentId, rawWait] of Object.entries(rawWaits)) {
			if (!agentId) continue;
			const wait = parseHeavyTurnWait(rawWait);
			if (wait) waitingByAgent[agentId] = wait;
		}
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
