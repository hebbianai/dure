import {
	ACCOUNT_USAGE_BY_AGENT_CAPABILITY,
	ACCOUNT_USAGE_BY_AGENT_COMPARE_CAPABILITY,
	ACCOUNT_USAGE_BY_AGENT_MAX_HOURS,
	ACCOUNT_USAGE_BY_AGENT_MIN_HOURS,
	type AccountUsageByAgentProvider,
	type AccountUsageByAgentSnapshot,
	hasAccountUsageRows,
	omittedAccountUsageCalls,
	parseAccountUsageByAgentSnapshot,
} from "../../../cli/lib/contracts/account-usage-by-agent.mjs";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

const DEFAULT_MAX_RESUME_ATTEMPTS = 4;
const DEFAULT_RESUME_DELAY_MS = 120;

export type AccountUsageByAgentReadResult =
	| {
			readonly kind: "ready";
			readonly snapshot: AccountUsageByAgentSnapshot;
			readonly routeAuthority: DureBackendRouteAuthorityV1;
			readonly compareSupported: boolean;
			readonly modelsSupported: boolean;
	  }
	| {
			readonly kind: "unsupported";
	  };

export interface ReadAccountUsageByAgentOptions {
	readonly profileId: string;
	readonly hours: number;
	readonly providerId?: AccountUsageByAgentProvider;
	readonly compare?: boolean;
	readonly invokeCommand?: DureBackendInvoke;
	readonly signal?: AbortSignal;
	readonly maxResumeAttempts?: number;
	readonly resumeDelayMs?: number;
	readonly sleep?: (ms: number) => Promise<void>;
}

function predatesAccountUsageByAgent(error: unknown): boolean {
	return (
		dureBackendCapabilityMissing(error, ACCOUNT_USAGE_BY_AGENT_CAPABILITY) ||
		dureBackendRefused(error, "backend_operation_unsupported")
	);
}

function createRequester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "account_usage_by_agent_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "account_usage_by_agent_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "account_usage_by_agent_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function defaultSleep(ms: number): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms));
}

function clampHours(hours: number): number {
	const rounded = Math.trunc(hours);
	if (!Number.isSafeInteger(rounded)) return 24;
	return Math.min(
		ACCOUNT_USAGE_BY_AGENT_MAX_HOURS,
		Math.max(ACCOUNT_USAGE_BY_AGENT_MIN_HOURS, rounded),
	);
}

/**
 * Read per-agent usage figures from one backend profile using the shared
 * `account_usage.by_agent` operation. Never polls in the background and never
 * issues per-login requests.
 *
 * Capability fallback:
 * - Missing `account_usage.by_agent.v1` -> `{ kind: "unsupported" }`.
 * - Missing `account_usage.by_agent.compare.v1` -> retries once without
 *   `compare` and sets `compareSupported: false`.
 * - Missing `account_usage.by_agent.models.v1` -> transport omits `models.v1`
 *   when undeclared and returns `agents: undefined` (`modelsSupported: false`).
 * - Regular transport/backend failures never downgrade capabilities.
 */
export async function readAccountUsageByAgent({
	profileId,
	hours,
	providerId,
	compare = true,
	invokeCommand,
	signal,
	maxResumeAttempts = DEFAULT_MAX_RESUME_ATTEMPTS,
	resumeDelayMs = DEFAULT_RESUME_DELAY_MS,
	sleep = defaultSleep,
}: ReadAccountUsageByAgentOptions): Promise<AccountUsageByAgentReadResult> {
	const request = createRequester(profileId, invokeCommand);
	const boundedHours = clampHours(hours);
	let requestCompare = compare;
	let compareSupported = compare;
	let best:
		| {
				snapshot: AccountUsageByAgentSnapshot;
				routeAuthority: DureBackendRouteAuthorityV1;
		  }
		| undefined;

	const attemptsLimit = Math.max(1, maxResumeAttempts);
	for (let attempt = 0; attempt < attemptsLimit; ) {
		if (signal?.aborted) break;
		const body: Record<string, unknown> = {
			schemaVersion: 1,
			hours: boundedHours,
			...(providerId ? { providerId } : {}),
			...(requestCompare ? { compare: true } : {}),
		};
		let response: Awaited<ReturnType<typeof request>>;
		try {
			response = await request(
				"account_usage.by_agent",
				body,
				{ kind: "complete_selected_snapshot" },
			);
		} catch (error) {
			if (predatesAccountUsageByAgent(error)) {
				return { kind: "unsupported" };
			}
			if (
				!best &&
				requestCompare &&
				dureBackendCapabilityMissing(
					error,
					ACCOUNT_USAGE_BY_AGENT_COMPARE_CAPABILITY,
				)
			) {
				requestCompare = false;
				compareSupported = false;
				continue;
			}
			if (
				best &&
				error instanceof DureBackendRequestError &&
				error.code === "backend_transport_timeout"
			) {
				break;
			}
			throw error;
		}
		attempt += 1;
		const parsed = parseAccountUsageByAgentSnapshot(response.result, {
			providerId,
			compare: requestCompare,
			models: "optional",
		});
		if (!parsed) {
			throw new DureBackendRequestError(
				// Not a refusal: account_usage_by_agent_response_invalid
				"account_usage_by_agent_response_invalid",
				t("ipc.dureRun.invalidResponse"),
				{ kind: "contract" },
			);
		}
		const resumable = parsed.resumable || parsed.previous?.resumable === true;
		if (
			!best ||
			!resumable ||
			hasAccountUsageRows(parsed) ||
			(!hasAccountUsageRows(best.snapshot) &&
				omittedAccountUsageCalls(parsed) >
					omittedAccountUsageCalls(best.snapshot))
		) {
			best = { snapshot: parsed, routeAuthority: response.routeAuthority };
		}
		if (!resumable || attempt >= attemptsLimit || signal?.aborted) break;
		await sleep(resumeDelayMs);
	}

	if (!best) {
		throw new DureBackendRequestError(
			// Not a refusal: account_usage_by_agent_aborted
			"account_usage_by_agent_aborted",
			t("ipc.dureRun.requestFailed"),
			{ kind: "transport" },
		);
	}

	const hasBreakdown =
		best.snapshot.agents !== undefined ||
		best.snapshot.rows.some((row) => row.breakdown !== undefined) ||
		best.snapshot.previous?.rows.some((row) => row.breakdown !== undefined) ===
			true;

	return {
		kind: "ready",
		snapshot: best.snapshot,
		routeAuthority: best.routeAuthority,
		compareSupported: compareSupported || hasBreakdown,
		modelsSupported: best.snapshot.agents !== undefined,
	};
}
