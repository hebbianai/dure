import { invoke } from "@tauri-apps/api/core";
import { t } from "@/lib/i18n";
import { asRecord, boundedNonEmptyString } from "@/lib/payloadGuards";

export type HubDiagnosticsState =
	| "running"
	| "running_without_record"
	| "not_running";

export type HubLaunchReason =
	| "first_start"
	| "restart_unreachable"
	| "replacement"
	| "activation_recovery"
	| "unspecified";

type HubExitCause =
	| "shutdown"
	| "error"
	| "signal"
	| "panic"
	| "unrecorded";

export interface HubPanicSummary {
	readonly atMs: number;
	readonly message: string | null;
	readonly location: string | null;
}

interface CurrentHubRun {
	readonly processId: number;
	readonly generation: string;
	readonly buildId: string | null;
	readonly startedAtMs: number;
	readonly uptimeMs: number;
	readonly lastAliveAtMs: number;
	readonly launchReason: HubLaunchReason;
	readonly launcherProcessId: number | null;
	readonly lastPanic: HubPanicSummary | null;
}

export interface LastHubExit {
	readonly processId: number;
	readonly generation: string;
	readonly buildId: string | null;
	readonly startedAtMs: number;
	readonly lastAliveAtMs: number;
	readonly cause: HubExitCause;
	readonly recordedAtMs: number | null;
	readonly uptimeMs: number;
	readonly signal: string | null;
	readonly error: string | null;
	readonly lastPanic: HubPanicSummary | null;
}

export interface HubDiagnosticsReport {
	readonly state: HubDiagnosticsState;
	readonly current: CurrentHubRun | null;
	readonly lastExit: LastHubExit | null;
}

const HUB_STATES = new Set<HubDiagnosticsState>([
	"running",
	"running_without_record",
	"not_running",
]);

const LAUNCH_REASONS = new Set<HubLaunchReason>([
	"first_start",
	"restart_unreachable",
	"replacement",
	"activation_recovery",
	"unspecified",
]);

const EXIT_CAUSES = new Set<HubExitCause>([
	"shutdown",
	"error",
	"signal",
	"panic",
	"unrecorded",
]);

function nonNegativeNumber(value: unknown): number | undefined {
	return typeof value === "number" && Number.isFinite(value) && value >= 0
		? value
		: undefined;
}

function positivePid(value: unknown): number | undefined {
	return typeof value === "number" &&
		Number.isSafeInteger(value) &&
		value > 0
		? value
		: undefined;
}

function nullableText(value: unknown, maxChars: number): string | null {
	return boundedNonEmptyString(value, maxChars) ? value : null;
}

function parsePanic(value: unknown): HubPanicSummary | null {
	const record = asRecord(value);
	if (!record) return null;
	const atMs = nonNegativeNumber(record.atMs);
	if (atMs === undefined) return null;
	return {
		atMs,
		message: nullableText(record.message, 512),
		location: nullableText(record.location, 512),
	};
}

function parseCurrent(value: unknown): CurrentHubRun | null {
	const record = asRecord(value);
	if (!record) return null;
	const processId = positivePid(record.processId);
	const startedAtMs = nonNegativeNumber(record.startedAtMs);
	const uptimeMs = nonNegativeNumber(record.uptimeMs);
	const lastAliveAtMs = nonNegativeNumber(record.lastAliveAtMs);
	if (
		processId === undefined ||
		!boundedNonEmptyString(record.generation, 128) ||
		startedAtMs === undefined ||
		uptimeMs === undefined ||
		lastAliveAtMs === undefined
	) {
		return null;
	}
	const launchReason =
		typeof record.launchReason === "string" &&
		LAUNCH_REASONS.has(record.launchReason as HubLaunchReason)
			? (record.launchReason as HubLaunchReason)
			: "unspecified";
	return {
		processId,
		generation: record.generation,
		buildId: nullableText(record.buildId, 256),
		startedAtMs,
		uptimeMs,
		lastAliveAtMs,
		launchReason,
		launcherProcessId: positivePid(record.launcherProcessId) ?? null,
		lastPanic: parsePanic(record.lastPanic),
	};
}

function parseLastExit(value: unknown): LastHubExit | null {
	const record = asRecord(value);
	if (!record) return null;
	const processId = positivePid(record.processId);
	const startedAtMs = nonNegativeNumber(record.startedAtMs);
	const lastAliveAtMs = nonNegativeNumber(record.lastAliveAtMs);
	const uptimeMs = nonNegativeNumber(record.uptimeMs);
	const cause =
		typeof record.cause === "string" &&
		EXIT_CAUSES.has(record.cause as HubExitCause)
			? (record.cause as HubExitCause)
			: undefined;
	if (
		processId === undefined ||
		!boundedNonEmptyString(record.generation, 128) ||
		startedAtMs === undefined ||
		lastAliveAtMs === undefined ||
		uptimeMs === undefined ||
		!cause
	) {
		return null;
	}
	return {
		processId,
		generation: record.generation,
		buildId: nullableText(record.buildId, 256),
		startedAtMs,
		lastAliveAtMs,
		cause,
		recordedAtMs: nonNegativeNumber(record.recordedAtMs) ?? null,
		uptimeMs,
		signal: nullableText(record.signal, 32),
		error: nullableText(record.error, 512),
		lastPanic: parsePanic(record.lastPanic),
	};
}

export function parseHubDiagnosticsReport(
	value: unknown,
): HubDiagnosticsReport | null {
	const record = asRecord(value);
	if (
		!record ||
		typeof record.state !== "string" ||
		!HUB_STATES.has(record.state as HubDiagnosticsState)
	) {
		return null;
	}
	return {
		state: record.state as HubDiagnosticsState,
		current: parseCurrent(record.current),
		lastExit: parseLastExit(record.lastExit),
	};
}

/** Reads `<DURE_HOME>/backend/hub-runs/` directly from disk so the diagnostics
 * view can report current uptime and previous exit even when the hub is down. */
export async function inspectLocalHubDiagnostics(): Promise<HubDiagnosticsReport> {
	const raw = await invoke<unknown>("dure_hub_diagnostics");
	const report = parseHubDiagnosticsReport(raw);
	if (!report) {
		throw new Error(t("usage.hubDiagnostics.loadFailed"));
	}
	return report;
}
