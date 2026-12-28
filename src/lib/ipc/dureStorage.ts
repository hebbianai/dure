import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { asRecord as record } from "@/lib/payloadGuards";

// Provider conversation storage on this computer's backend (#4898).
// Only this computer's backend is asked, so a backend over SSH is never
// checked for `storage.conversations.v1`.

/** Bounded walk time for an interactive Settings → Storage refresh, comfortably
 * inside the local backend transport's default 45-second deadline. */
export const CONVERSATION_MEASURE_TIME_LIMIT_MS = 30_000;

/** Bounded unlink budget for one removal request so a huge removal stops
 * cleanly between two conversations and reports progress + remaining count
 * well inside the desktop transport's 45-second deadline (#4898). */
export const CONVERSATION_REMOVE_TIME_LIMIT_MS = 20_000;

/** Bounded post-removal re-measure budget paired with
 * `CONVERSATION_REMOVE_TIME_LIMIT_MS` (20s + 12s = 32s < 45s). */
export const CONVERSATION_POST_REMOVE_MEASURE_TIME_LIMIT_MS = 12_000;

interface ClaudeRetentionSettings {
	readonly present: boolean;
	readonly cleanupPeriodDays: number;
	readonly isDefault: boolean;
	readonly settingsPath: string | null;
}

interface GeminiRetentionSettings {
	readonly present: boolean;
	readonly enabled: boolean;
	readonly maxAge: string | null;
	readonly settingsPath: string | null;
}

export interface ProviderRetentionSettings {
	readonly claude: ClaudeRetentionSettings;
	readonly gemini: GeminiRetentionSettings;
}

export interface ConversationProviderBytes {
	readonly provider: string;
	readonly totalBytes: number;
	readonly fileCount: number;
	readonly oldBytes: number;
	readonly oldConversationCount: number;
	readonly helperBytes: number;
}

export interface ConversationProjectBytes {
	readonly projectId: string;
	readonly displayName: string;
	readonly totalBytes: number;
	readonly fileCount: number;
	readonly oldBytes: number;
	readonly oldConversationCount: number;
	readonly helperBytes: number;
	readonly providers: readonly ConversationProviderBytes[];
}

export interface ConversationOtherBytes {
	readonly totalBytes: number;
	readonly fileCount: number;
	readonly oldBytes: number;
	readonly oldConversationCount: number;
	readonly helperBytes: number;
	readonly providers: readonly ConversationProviderBytes[];
}

export interface ConversationStorageSnapshot {
	readonly schemaVersion: 1;
	readonly measuredAtMs: number;
	readonly stoppedEarly: boolean;
	readonly elapsedMs: number;
	readonly totalBytes: number;
	readonly fileCount: number;
	readonly oldBytes: number;
	readonly oldConversationCount: number;
	readonly helperBytes: number;
	readonly projects: readonly ConversationProjectBytes[];
	readonly other: ConversationOtherBytes | null;
	readonly providersWithoutCleanup: readonly string[];
}

export interface ConversationStorageReport {
	readonly schemaVersion: 1;
	readonly oldCutoffDays: number;
	readonly retention: ProviderRetentionSettings;
	readonly snapshot: ConversationStorageSnapshot | null;
}

export interface ConversationRemovalResult {
	readonly schemaVersion: 1;
	readonly projectId: string;
	readonly removedConversations: number;
	readonly removedFiles: number;
	readonly freedBytes: number;
	readonly keptConversations: number;
	readonly remainingConversations: number;
	readonly unverifiedTerminals: boolean;
	readonly failedConversations: number;
	readonly errors: readonly string[];
	readonly report: ConversationStorageReport;
}

const requester = () =>
	createDureBackendRequester({
		profileId: "local",
		invalidResponseCode: "storage_inspection_failed",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "storage_conversations_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "storage_conversations_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});

function contractError(): DureBackendRequestError {
	return new DureBackendRequestError(
		"storage_inspection_failed",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

function nonNegativeInt(value: unknown): number | null {
	return typeof value === "number" && Number.isFinite(value) && value >= 0
		? value
		: null;
}

function optionalString(value: unknown): string | null | undefined {
	if (value === undefined || value === null) return null;
	return typeof value === "string" ? value : undefined;
}

interface ByteCounts {
	readonly totalBytes: number;
	readonly fileCount: number;
	readonly oldBytes: number;
	readonly oldConversationCount: number;
	readonly helperBytes: number;
}

function parseByteCounts(value: Record<string, unknown>): ByteCounts | null {
	const totalBytes = nonNegativeInt(value.totalBytes);
	const fileCount = nonNegativeInt(value.fileCount);
	const oldBytes = nonNegativeInt(value.oldBytes);
	const oldConversationCount = nonNegativeInt(value.oldConversationCount);
	const helperBytes =
		value.helperBytes === undefined ? 0 : nonNegativeInt(value.helperBytes);
	if (
		totalBytes === null ||
		fileCount === null ||
		oldBytes === null ||
		oldConversationCount === null ||
		helperBytes === null
	) {
		return null;
	}
	return {
		totalBytes,
		fileCount,
		oldBytes,
		oldConversationCount,
		helperBytes,
	};
}

function parseProviderBytes(raw: unknown): ConversationProviderBytes | null {
	const value = record(raw);
	const id = value?.provider;
	if (!value || typeof id !== "string") return null;
	const counts = parseByteCounts(value);
	if (!counts) return null;
	return { provider: id, ...counts };
}

function parseProviders(raw: unknown): ConversationProviderBytes[] | null {
	if (!Array.isArray(raw)) return null;
	const out: ConversationProviderBytes[] = [];
	for (const item of raw) {
		const parsed = parseProviderBytes(item);
		if (!parsed) return null;
		out.push(parsed);
	}
	return out;
}

function parseProjectBytes(raw: unknown): ConversationProjectBytes | null {
	const value = record(raw);
	if (
		!value ||
		typeof value.projectId !== "string" ||
		typeof value.displayName !== "string"
	) {
		return null;
	}
	const counts = parseByteCounts(value);
	const providers = parseProviders(value.providers);
	if (!counts || !providers) return null;
	return {
		projectId: value.projectId,
		displayName: value.displayName,
		...counts,
		providers,
	};
}

function parseOtherBytes(raw: unknown): ConversationOtherBytes | null {
	const value = record(raw);
	if (!value) return null;
	const counts = parseByteCounts(value);
	const providers = parseProviders(value.providers);
	if (!counts || !providers) return null;
	return { ...counts, providers };
}

function parseSnapshot(raw: unknown): ConversationStorageSnapshot | null {
	const value = record(raw);
	if (value?.schemaVersion !== 1) return null;
	const measuredAtMs = nonNegativeInt(value.measuredAtMs);
	const elapsedMs = nonNegativeInt(value.elapsedMs);
	const counts = parseByteCounts(value);
	if (
		typeof value.stoppedEarly !== "boolean" ||
		measuredAtMs === null ||
		elapsedMs === null ||
		!counts ||
		!Array.isArray(value.projects)
	) {
		return null;
	}
	const projects: ConversationProjectBytes[] = [];
	for (const item of value.projects) {
		const parsed = parseProjectBytes(item);
		if (!parsed) return null;
		projects.push(parsed);
	}
	const other =
		value.other === undefined || value.other === null
			? null
			: parseOtherBytes(value.other);
	if (value.other !== undefined && value.other !== null && !other) return null;
	const rawNoCleanup = value.providersWithoutCleanup ?? [];
	if (
		!Array.isArray(rawNoCleanup) ||
		rawNoCleanup.some((item) => typeof item !== "string")
	) {
		return null;
	}
	return {
		schemaVersion: 1,
		measuredAtMs,
		stoppedEarly: value.stoppedEarly,
		elapsedMs,
		...counts,
		projects,
		other,
		providersWithoutCleanup: rawNoCleanup as string[],
	};
}

function parseRetention(raw: unknown): ProviderRetentionSettings | null {
	const value = record(raw);
	const claude = record(value?.claude);
	const gemini = record(value?.gemini);
	if (!claude || !gemini) return null;
	const cleanupPeriodDays = nonNegativeInt(claude.cleanupPeriodDays);
	const claudeSettingsPath = optionalString(claude.settingsPath);
	const geminiMaxAge = optionalString(gemini.maxAge);
	const geminiSettingsPath = optionalString(gemini.settingsPath);
	if (
		typeof claude.present !== "boolean" ||
		typeof claude.isDefault !== "boolean" ||
		cleanupPeriodDays === null ||
		claudeSettingsPath === undefined ||
		typeof gemini.present !== "boolean" ||
		typeof gemini.enabled !== "boolean" ||
		geminiMaxAge === undefined ||
		geminiSettingsPath === undefined
	) {
		return null;
	}
	return {
		claude: {
			present: claude.present,
			cleanupPeriodDays,
			isDefault: claude.isDefault,
			settingsPath: claudeSettingsPath,
		},
		gemini: {
			present: gemini.present,
			enabled: gemini.enabled,
			maxAge: geminiMaxAge,
			settingsPath: geminiSettingsPath,
		},
	};
}

export function parseConversationStorageReport(
	raw: unknown,
): ConversationStorageReport | null {
	const value = record(raw);
	if (value?.schemaVersion !== 1) return null;
	const oldCutoffDays = nonNegativeInt(value.oldCutoffDays);
	const retention = parseRetention(value.retention);
	if (oldCutoffDays === null || !retention) return null;
	const snapshot =
		value.snapshot === undefined || value.snapshot === null
			? null
			: parseSnapshot(value.snapshot);
	if (value.snapshot !== undefined && value.snapshot !== null && !snapshot) {
		return null;
	}
	return {
		schemaVersion: 1,
		oldCutoffDays,
		retention,
		snapshot,
	};
}

/** Reads the persisted conversation storage snapshot and live provider
 * retention settings (mode `"cached"`, zero directory walk), or performs one
 * bounded background-priority measurement (mode `"measure"`). */
export async function inspectConversationStorage(options: {
	mode: "cached" | "measure";
	timeLimitMs?: number;
}): Promise<ConversationStorageReport> {
	const body: Record<string, unknown> = {
		schemaVersion: 1,
		mode: options.mode,
	};
	if (options.mode === "measure" && options.timeLimitMs !== undefined) {
		body.timeLimitMs = options.timeLimitMs;
	}
	const response = await requester()("storage.conversations.inspect", body);
	const parsed = parseConversationStorageReport(response.result);
	if (!parsed) throw contractError();
	return parsed;
}

export function parseConversationRemovalResult(
	raw: unknown,
): ConversationRemovalResult | null {
	const value = record(raw);
	if (
		!value ||
		value.schemaVersion !== 1 ||
		typeof value.projectId !== "string" ||
		value.projectId.length === 0
	) {
		return null;
	}
	const removedConversations = nonNegativeInt(value.removedConversations);
	const removedFiles = nonNegativeInt(value.removedFiles);
	const freedBytes = nonNegativeInt(value.freedBytes);
	const keptConversations = nonNegativeInt(value.keptConversations);
	const remainingConversations =
		value.remainingConversations === undefined
			? 0
			: nonNegativeInt(value.remainingConversations);
	const unverifiedTerminals =
		value.unverifiedTerminals === undefined
			? false
			: typeof value.unverifiedTerminals === "boolean"
				? value.unverifiedTerminals
				: null;
	const failedConversations = nonNegativeInt(value.failedConversations);
	const rawErrors = value.errors ?? [];
	const report = parseConversationStorageReport(value);
	if (
		removedConversations === null ||
		removedFiles === null ||
		freedBytes === null ||
		keptConversations === null ||
		remainingConversations === null ||
		unverifiedTerminals === null ||
		failedConversations === null ||
		!Array.isArray(rawErrors) ||
		rawErrors.some((entry) => typeof entry !== "string") ||
		!report
	) {
		return null;
	}
	return {
		schemaVersion: 1,
		projectId: value.projectId,
		removedConversations,
		removedFiles,
		freedBytes,
		keptConversations,
		remainingConversations,
		unverifiedTerminals,
		failedConversations,
		errors: rawErrors as string[],
		report,
	};
}

/** Removes old (>14d) unprotected conversations of one registered local
 * project after explicit confirmation in Settings → Storage (#4898).
 * Sends the measurement timestamp, conversation count, and provider IDs the
 * person confirmed so the backend never removes beyond that agreement. */
export async function removeProjectOldConversations(options: {
	projectId: string;
	measuredAtMs: number;
	expectedConversations: number;
	providers: readonly string[];
	removeTimeLimitMs?: number;
	timeLimitMs?: number;
}): Promise<ConversationRemovalResult> {
	const body: Record<string, unknown> = {
		schemaVersion: 1,
		projectId: options.projectId,
		measuredAtMs: options.measuredAtMs,
		expectedConversations: options.expectedConversations,
		providers: [...options.providers],
	};
	if (options.removeTimeLimitMs !== undefined) {
		body.removeTimeLimitMs = options.removeTimeLimitMs;
	}
	if (options.timeLimitMs !== undefined) {
		body.timeLimitMs = options.timeLimitMs;
	}
	const response = await requester()("storage.conversations.remove", body);
	const parsed = parseConversationRemovalResult(response.result);
	if (!parsed) throw contractError();
	return parsed;
}
