import { beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import type {
	QueuedStartRestore,
	QueuedStartSummary,
} from "@/lib/ipc/dureAgentStartQueue";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import {
	canStartQueuedItemNow,
	formatQueueAddedTime,
	formatQueueWaitReason,
	normalizeWorkingAgentsLimit,
	parseQueueItemKey,
	patchQueuedStartRestore,
	queueItemKey,
	queueMatchesSearch,
	queueRecoveryKind,
} from "./workStartQueue";

function summary(
	overrides: Partial<QueuedStartSummary> = {},
): QueuedStartSummary {
	return {
		queueId: "queue-abc",
		idempotencyKey: "key-abc",
		position: 1,
		title: "Check queue tests",
		projectName: "dure",
		providerId: "claude",
		accountName: "Work",
		model: "sonnet",
		effort: "high",
		permissionMode: "require_approvals",
		notePreview: "Run the unit tests",
		createdAtMs: Date.UTC(2026, 6, 15, 14, 12),
		updatedAtMs: Date.UTC(2026, 6, 15, 14, 12),
		waitReason: {
			kind: "computer_busy",
			workingAgents: 4,
			maxWorking: 4,
			loadCritical: false,
			memoryCritical: false,
		},
		canStartNow: true,
		unreadable: false,
		...overrides,
	};
}

describe("workStartQueue domain helpers", () => {
	beforeEach(() => {
		setLang("en");
	});
	it("clamps working-agents limits into [1, 32]", () => {
		expect(normalizeWorkingAgentsLimit(0)).toBe(1);
		expect(normalizeWorkingAgentsLimit(-4)).toBe(1);
		expect(normalizeWorkingAgentsLimit(4.9)).toBe(4);
		expect(normalizeWorkingAgentsLimit(99)).toBe(32);
		expect(normalizeWorkingAgentsLimit(Number.NaN)).toBe(1);
	});

	it("round-trips composite profile + queueId keys", () => {
		const key = queueItemKey("local", "queue-123");
		expect(parseQueueItemKey(key)).toEqual({
			profileId: "local",
			queueId: "queue-123",
		});
		expect(parseQueueItemKey("invalid")).toBeNull();
	});

	it("enables Start now when waiting for this computer and disables it when login has no room or config was removed", () => {
		expect(canStartQueuedItemNow(summary())).toBe(true);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "usage_limit",
						providerId: "claude",
						accountName: "Work",
						resetsAtMs: Date.UTC(2026, 6, 15, 16, 0),
						fromLaunch: false,
					},
					canStartNow: false,
				}),
			),
		).toBe(false);
		// Even a launch-time usage_limit keeps Start now disabled while login has no room.
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "usage_limit",
						providerId: "claude",
						accountName: "Work",
						resetsAtMs: Date.UTC(2026, 6, 15, 16, 0),
						fromLaunch: true,
					},
					canStartNow: true,
				}),
			),
		).toBe(false);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "account_removed",
						providerId: "claude",
						accountName: "Work",
						fromLaunch: true,
					},
					canStartNow: true,
				}),
			),
		).toBe(false);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "model_unavailable",
						providerId: "claude",
						model: "old-model",
						fromLaunch: true,
					},
					canStartNow: true,
				}),
			),
		).toBe(false);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "permission_removed",
						providerId: "claude",
					},
					canStartNow: false,
				}),
			),
		).toBe(false);
		// Transient launch failures remain retryable via Start now.
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "start_blocked",
						code: "temporary_error",
						fromLaunch: true,
					},
					canStartNow: true,
				}),
			),
		).toBe(true);
		expect(canStartQueuedItemNow(summary({ unreadable: true }))).toBe(false);
	});

	it("identifies single-field recovery kinds", () => {
		expect(
			queueRecoveryKind({
				kind: "account_removed",
				providerId: "claude",
				accountName: "Work",
				fromLaunch: false,
			}),
		).toBe("account");
		expect(
			queueRecoveryKind({
				kind: "model_unavailable",
				providerId: "claude",
				model: "opus",
				fromLaunch: false,
			}),
		).toBe("model");
		expect(
			queueRecoveryKind({
				kind: "permission_removed",
				providerId: "claude",
			}),
		).toBe("permission");
		expect(
			queueRecoveryKind({
				kind: "computer_busy",
				workingAgents: 4,
				maxWorking: 4,
				loadCritical: false,
				memoryCritical: false,
			}),
		).toBeNull();
	});

	it("formats wait reasons and Added times with dayAndClockIn (clock today, date+clock another day) and names remote servers", () => {
		const nowMs = new Date(2026, 6, 15, 10, 0).getTime();
		const todayReset = new Date(2026, 6, 15, 14, 30).getTime();
		const tomorrowReset = new Date(2026, 6, 16, 9, 15).getTime();

		const todayText = formatQueueWaitReason(
			{
				kind: "usage_limit",
				providerId: "claude",
				accountName: "Work",
				resetsAtMs: todayReset,
				fromLaunch: false,
			},
			nowMs,
			"en",
		);
		expect(todayText).toBe(
			`Claude Code (Work) is at its limit until ${dayAndClockIn("en", todayReset, nowMs)}.`,
		);

		const tomorrowText = formatQueueWaitReason(
			{
				kind: "usage_limit",
				providerId: "codex",
				accountName: null,
				resetsAtMs: tomorrowReset,
				fromLaunch: false,
			},
			nowMs,
			"en",
		);
		expect(tomorrowText).toBe(
			`Codex is at its limit until ${dayAndClockIn("en", tomorrowReset, nowMs)}.`,
		);

		const serverBusy = formatQueueWaitReason(
			{
				kind: "computer_busy",
				workingAgents: 4,
				maxWorking: 4,
				loadCritical: false,
				memoryCritical: false,
			},
			nowMs,
			"en",
			{ serverName: "build-box" },
		);
		expect(serverBusy).toBe(
			"Waits for room on build-box (4 of 4 working).",
		);

		const folderTrust = formatQueueWaitReason(
			{
				kind: "folder_unavailable",
				trustRequired: true,
				fromLaunch: false,
			},
			nowMs,
			"en",
			{ providerId: "claude" },
		);
		expect(folderTrust).toBe(
			"Claude Code doesn't trust this folder yet. Start now asks you.",
		);

		const notInstalledOnServer = formatQueueWaitReason(
			{
				kind: "start_blocked",
				code: "not_installed",
				fromLaunch: false,
			},
			nowMs,
			"en",
			{ serverName: "build-box", providerId: "codex" },
		);
		expect(notInstalledOnServer).toBe(
			"Codex isn't installed on build-box. Install it, then press Start now.",
		);

		expect(formatQueueAddedTime(todayReset, nowMs, "en")).toBe(
			dayAndClockIn("en", todayReset, nowMs),
		);
		expect(formatQueueAddedTime(tomorrowReset, nowMs, "en")).toBe(
			dayAndClockIn("en", tomorrowReset, nowMs),
		);
	});

	it("patches only the chosen field in restore while preserving prompt, attachments, place, worktree, name, and options", () => {
		const restore: QueuedStartRestore = {
			start: {
				schemaVersion: 1,
				idempotencyKey: "old-key",
				note: "Investigate flaky test",
				attachments: ["/tmp/screenshot.png"],
				place: { kind: "folder", path: "/repo/dure" },
				worktree: { kind: "new_worktree" },
				name: "steady-owl",
				providerId: "claude",
				executionProfile: {
					kind: "credential_reference",
					reference_id: "removed-acct",
					credential_generation: "gen-old",
				},
				accountChoice: "fixed",
				model: "sonnet",
				effort: "high",
				permissionOverride: "auto_edit",
			},
			permissionInherited: false,
			source: "desktop_or_cli",
			notify: "attention",
			noRecovery: true,
			ephemeral: false,
		};

		const accountPatched = patchQueuedStartRestore(
			restore,
			{
				kind: "account",
				executionProfile: {
					kind: "credential_reference",
					reference_id: "acct-2",
					credential_generation: "gen-new",
				},
			},
			"fresh-key-1",
		);
		expect(accountPatched.idempotencyKey).toBe("fresh-key-1");
		expect(accountPatched.start.idempotencyKey).toBe("fresh-key-1");
		expect(accountPatched.start.note).toBe("Investigate flaky test");
		expect(accountPatched.start.attachments).toEqual(["/tmp/screenshot.png"]);
		expect(accountPatched.start.place).toEqual({
			kind: "folder",
			path: "/repo/dure",
		});
		expect(accountPatched.start.worktree).toEqual({ kind: "new_worktree" });
		expect(accountPatched.start.name).toBe("steady-owl");
		expect(accountPatched.start.model).toBe("sonnet");
		expect(accountPatched.start.effort).toBe("high");
		expect(accountPatched.start.permissionOverride).toBe("auto_edit");
		expect(accountPatched.start.executionProfile).toEqual({
			kind: "credential_reference",
			reference_id: "acct-2",
			credential_generation: "gen-new",
		});
		expect(accountPatched.notify).toBe("attention");
		expect(accountPatched.noRecovery).toBe(true);

		const modelPatched = patchQueuedStartRestore(
			restore,
			{ kind: "model", model: "opus" },
			"fresh-key-2",
		);
		expect(modelPatched.start.model).toBe("opus");
		expect(modelPatched.start.effort).toBeUndefined();
		expect(modelPatched.start.executionProfile).toEqual(
			restore.start.executionProfile,
		);

		const permissionPatched = patchQueuedStartRestore(
			restore,
			{ kind: "permission", permission: "inherit" },
			"fresh-key-3",
		);
		expect(permissionPatched.start.permissionOverride).toBeUndefined();
		expect(permissionPatched.start.model).toBe("sonnet");
	});

	it("matches search across title, project, account, provider, and preview", () => {
		const entry = {
			key: queueItemKey("local", "queue-abc"),
			profileId: "local",
			item: summary(),
		};
		expect(queueMatchesSearch(entry, "")).toBe(true);
		expect(queueMatchesSearch(entry, "auth")).toBe(false);
		expect(queueMatchesSearch(entry, "queue")).toBe(true);
		expect(queueMatchesSearch(entry, "dure")).toBe(true);
		expect(queueMatchesSearch(entry, "Claude")).toBe(true);
		expect(queueMatchesSearch(entry, "unit tests")).toBe(true);
	});
});
