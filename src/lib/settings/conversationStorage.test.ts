import { describe, expect, it } from "vitest";
import type {
	ConversationStorageReport,
	ConversationStorageSnapshot,
} from "@/lib/ipc/dureStorage";
import {
	conversationRows,
	parseGeminiRetentionAge,
	STALE_CONVERSATION_SNAPSHOT_MS,
	shouldMeasureConversationsOnOpen,
	stoppedElapsedSeconds,
} from "@/lib/settings/conversationStorage";

const GIB = 1024 ** 3;

function reportWith(
	snapshot: ConversationStorageSnapshot | null,
): ConversationStorageReport {
	return {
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
		snapshot,
	};
}

function snapshotAt(measuredAtMs: number): ConversationStorageSnapshot {
	return {
		schemaVersion: 1,
		measuredAtMs,
		stoppedEarly: false,
		elapsedMs: 1_400,
		totalBytes: 45 * GIB,
		fileCount: 200,
		oldBytes: 30 * GIB,
		oldConversationCount: 15,
		helperBytes: 12 * GIB,
		projects: [
			{
				projectId: "dure",
				displayName: "dure",
				totalBytes: 41 * GIB,
				fileCount: 180,
				oldBytes: 30 * GIB,
				oldConversationCount: 15,
				helperBytes: 12 * GIB,
				providers: [
					{
						provider: "claude",
						totalBytes: 38 * GIB,
						fileCount: 170,
						oldBytes: 28 * GIB,
						oldConversationCount: 14,
						helperBytes: 12 * GIB,
					},
					{
						provider: "codex",
						totalBytes: 3 * GIB,
						fileCount: 10,
						oldBytes: 2 * GIB,
						oldConversationCount: 1,
						helperBytes: 0,
					},
				],
			},
			{
				projectId: "tools",
				displayName: "tools",
				totalBytes: 2 * GIB,
				fileCount: 12,
				oldBytes: 0,
				oldConversationCount: 0,
				helperBytes: 0,
				providers: [
					{
						provider: "claude",
						totalBytes: 2 * GIB,
						fileCount: 12,
						oldBytes: 0,
						oldConversationCount: 0,
						helperBytes: 0,
					},
				],
			},
		],
		other: {
			totalBytes: 2 * GIB,
			fileCount: 8,
			oldBytes: 1 * GIB,
			oldConversationCount: 3,
			helperBytes: 0,
			providers: [
				{
					provider: "antigravity",
					totalBytes: 2 * GIB,
					fileCount: 8,
					oldBytes: 1 * GIB,
					oldConversationCount: 3,
					helperBytes: 0,
				},
			],
		},
		providersWithoutCleanup: ["codex", "antigravity"],
	};
}

describe("conversationStorage rules", () => {
	it("measures automatically on open only when missing or older than 24 hours", () => {
		const now = 2_000_000_000_000;
		expect(shouldMeasureConversationsOnOpen(reportWith(null), now)).toBe(true);
		expect(
			shouldMeasureConversationsOnOpen(
				reportWith(snapshotAt(now - STALE_CONVERSATION_SNAPSHOT_MS)),
				now,
			),
		).toBe(false);
		expect(
			shouldMeasureConversationsOnOpen(
				reportWith(snapshotAt(now - STALE_CONVERSATION_SNAPSHOT_MS - 1)),
				now,
			),
		).toBe(true);
	});

	it("builds one row per project with provider breakdown only when >1 provider, and Other folders last", () => {
		const rows = conversationRows(snapshotAt(1_000), {
			name: "Other folders",
			subtitle: "Outside your projects, or started outside Dure",
		});
		expect(rows).toEqual([
			{
				key: "project:dure",
				projectId: "dure",
				name: "dure",
				subtitle: null,
				size: "41 GB",
				oldSize: "30 GB",
				oldConversationCount: 15,
				oldProviderIds: ["claude", "codex"],
				oldProviderLabels: ["Claude Code", "Codex"],
				providersBreakdown: "Claude Code 38 GB, Codex 3 GB",
			},
			{
				key: "project:tools",
				projectId: "tools",
				name: "tools",
				subtitle: null,
				size: "2 GB",
				oldSize: null,
				oldConversationCount: 0,
				oldProviderIds: [],
				oldProviderLabels: [],
				providersBreakdown: null,
			},
			{
				key: "other",
				projectId: null,
				name: "Other folders",
				subtitle: "Outside your projects, or started outside Dure",
				size: "2 GB",
				oldSize: "1 GB",
				oldConversationCount: 3,
				oldProviderIds: [],
				oldProviderLabels: [],
				providersBreakdown: null,
			},
		]);
	});

	it("clamps elapsed time to at least 1 second", () => {
		expect(stoppedElapsedSeconds(0)).toBe(1);
		expect(stoppedElapsedSeconds(29_600)).toBe(30);
	});

	it("parses Gemini retention maxAge into whole days or hours and rejects unreadable values", () => {
		expect(parseGeminiRetentionAge("7d")).toEqual({ unit: "day", count: 7 });
		expect(parseGeminiRetentionAge("1D")).toEqual({ unit: "day", count: 1 });
		expect(parseGeminiRetentionAge("2w")).toEqual({ unit: "day", count: 14 });
		expect(parseGeminiRetentionAge("12h")).toEqual({ unit: "hour", count: 12 });
		expect(parseGeminiRetentionAge("0d")).toBeNull();
		expect(parseGeminiRetentionAge("soon")).toBeNull();
		expect(parseGeminiRetentionAge(null)).toBeNull();
	});
});
