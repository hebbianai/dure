import { afterEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
	invoke: (...args: unknown[]) => invoke(...args),
}));

import {
	CONVERSATION_MEASURE_TIME_LIMIT_MS,
	CONVERSATION_POST_REMOVE_MEASURE_TIME_LIMIT_MS,
	CONVERSATION_REMOVE_TIME_LIMIT_MS,
	inspectConversationStorage,
	parseConversationRemovalResult,
	parseConversationStorageReport,
	removeProjectOldConversations,
} from "@/lib/ipc/dureStorage";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const VALID_REPORT = {
	schemaVersion: 1,
	oldCutoffDays: 14,
	retention: {
		claude: {
			present: true,
			cleanupPeriodDays: 30,
			isDefault: true,
			settingsPath: "/tmp/home/.claude/settings.json",
		},
		gemini: {
			present: false,
			enabled: true,
			maxAge: "30d",
			settingsPath: null,
		},
	},
	snapshot: {
		schemaVersion: 1,
		measuredAtMs: 1_798_432_618_000,
		stoppedEarly: false,
		elapsedMs: 420,
		totalBytes: 41 * 1024 ** 3,
		fileCount: 120,
		oldBytes: 30 * 1024 ** 3,
		oldConversationCount: 12,
		helperBytes: 10 * 1024 ** 3,
		projects: [
			{
				projectId: "dure",
				displayName: "dure",
				totalBytes: 41 * 1024 ** 3,
				fileCount: 120,
				oldBytes: 30 * 1024 ** 3,
				oldConversationCount: 12,
				helperBytes: 10 * 1024 ** 3,
				providers: [
					{
						provider: "claude",
						totalBytes: 38 * 1024 ** 3,
						fileCount: 110,
						oldBytes: 28 * 1024 ** 3,
						oldConversationCount: 11,
						helperBytes: 10 * 1024 ** 3,
					},
					{
						provider: "codex",
						totalBytes: 3 * 1024 ** 3,
						fileCount: 10,
						oldBytes: 2 * 1024 ** 3,
						oldConversationCount: 1,
						helperBytes: 0,
					},
				],
			},
		],
		other: null,
		providersWithoutCleanup: ["codex"],
	},
};

function envelope(result: unknown) {
	const routeAuthority = testDureBackendRouteAuthority("local", "gen-1");
	return {
		schemaVersion: 1,
		routeAuthority,
		backendId: routeAuthority.backend.id,
		backendGeneration: routeAuthority.backend.generation,
		result,
	};
}

afterEach(() => {
	invoke.mockReset();
});

describe("dureStorage IPC", () => {
	it("sends cached and measure requests to the local backend only", async () => {
		invoke.mockResolvedValueOnce(
			envelope({ ...VALID_REPORT, snapshot: null }),
		);
		const cached = await inspectConversationStorage({ mode: "cached" });
		expect(cached.snapshot).toBeNull();
		expect(cached.retention.claude.cleanupPeriodDays).toBe(30);
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: "storage.conversations.inspect",
			body: { schemaVersion: 1, mode: "cached" },
		});

		invoke.mockResolvedValueOnce(envelope(VALID_REPORT));
		const measured = await inspectConversationStorage({
			mode: "measure",
			timeLimitMs: CONVERSATION_MEASURE_TIME_LIMIT_MS,
		});
		expect(measured.snapshot?.fileCount).toBe(120);
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: "storage.conversations.inspect",
			body: {
				schemaVersion: 1,
				mode: "measure",
				timeLimitMs: CONVERSATION_MEASURE_TIME_LIMIT_MS,
			},
		});
	});

	it("rejects malformed payloads at the boundary", () => {
		expect(parseConversationStorageReport({ schemaVersion: 2 })).toBeNull();
		expect(
			parseConversationStorageReport({
				...VALID_REPORT,
				snapshot: { ...VALID_REPORT.snapshot, totalBytes: -1 },
			}),
		).toBeNull();
		expect(parseConversationRemovalResult({ schemaVersion: 1 })).toBeNull();
		expect(
			parseConversationRemovalResult({
				...VALID_REPORT,
				projectId: "dure",
				removedConversations: 0,
				removedFiles: 0,
				freedBytes: 0,
				keptConversations: 0,
				remainingConversations: -1,
				unverifiedTerminals: false,
				failedConversations: 0,
				errors: [],
			}),
		).toBeNull();
		expect(
			parseConversationRemovalResult({
				...VALID_REPORT,
				projectId: "dure",
				removedConversations: 0,
				removedFiles: 0,
				freedBytes: 0,
				keptConversations: 0,
				remainingConversations: 0,
				unverifiedTerminals: "yes",
				failedConversations: 0,
				errors: [],
			}),
		).toBeNull();
	});

	it("sends per-project removal to the local backend only and parses the result", async () => {
		invoke.mockResolvedValueOnce(
			envelope({
				...VALID_REPORT,
				projectId: "dure",
				removedConversations: 12,
				removedFiles: 96,
				freedBytes: 30 * 1024 ** 3,
				keptConversations: 1,
				remainingConversations: 3,
				unverifiedTerminals: true,
				failedConversations: 0,
				errors: [],
			}),
		);
		const removed = await removeProjectOldConversations({
			projectId: "dure",
			measuredAtMs: VALID_REPORT.snapshot.measuredAtMs,
			expectedConversations: 12,
			providers: ["claude", "codex"],
			removeTimeLimitMs: CONVERSATION_REMOVE_TIME_LIMIT_MS,
			timeLimitMs: CONVERSATION_POST_REMOVE_MEASURE_TIME_LIMIT_MS,
		});
		expect(removed.removedConversations).toBe(12);
		expect(removed.freedBytes).toBe(30 * 1024 ** 3);
		expect(removed.keptConversations).toBe(1);
		expect(removed.remainingConversations).toBe(3);
		expect(removed.unverifiedTerminals).toBe(true);
		expect(removed.report.snapshot?.fileCount).toBe(120);
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: "storage.conversations.remove",
			body: {
				schemaVersion: 1,
				projectId: "dure",
				measuredAtMs: VALID_REPORT.snapshot.measuredAtMs,
				expectedConversations: 12,
				providers: ["claude", "codex"],
				removeTimeLimitMs: CONVERSATION_REMOVE_TIME_LIMIT_MS,
				timeLimitMs: CONVERSATION_POST_REMOVE_MEASURE_TIME_LIMIT_MS,
			},
		});
	});
});
