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
	groupQueuedWorkEntries,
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
		// Retryable launch failures and not_installed allow Start now; permanent blocks keep it off.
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
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "start_blocked",
						code: "not_installed",
						fromLaunch: false,
					},
					canStartNow: true,
				}),
			),
		).toBe(true);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "start_blocked",
						code: "unsupported_plan",
						fromLaunch: false,
					},
					canStartNow: true,
				}),
			),
		).toBe(false);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "folder_unavailable",
						trustRequired: true,
						fromLaunch: true,
					},
					canStartNow: true,
				}),
			),
		).toBe(true);
		expect(
			canStartQueuedItemNow(
				summary({
					waitReason: {
						kind: "folder_unavailable",
						trustRequired: true,
						fromLaunch: false,
					},
					canStartNow: true,
				}),
			),
		).toBe(false);
		expect(canStartQueuedItemNow(summary({ unreadable: true }))).toBe(false);
	});

	it("points an unnamed automatic model back to the list for its kind", () => {
		const reason = { kind: "model_unavailable", providerId: "auto", model: null, fromLaunch: false } as const;
		expect(formatQueueWaitReason(reason, 0)).toBe(
			"No model for this kind of work is available. Change the list in Settings, or take this out of line.",
		);
		expect(formatQueueWaitReason({ ...reason, providerId: "codex" }, 0)).toBe("The chosen model isn't available. Choose another model.");
		expect(formatQueueWaitReason({ ...reason, model: "River" }, 0)).toBe("The model River isn't available. Choose another model.");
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

	it.each([
		[
			"en",
			"Waits for room on this computer (4 of 4 working). Press Start now, or raise the limit in Settings › Agents.",
			"Waits for room on build-box (4 of 4 working). Press Start now, or raise the limit on build-box with `dure runs queue limit`.",
		],
		[
			"ko",
			"이 컴퓨터에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 설정 › 에이전트에서 한도를 늘리세요.",
			"build-box에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 build-box에서 `dure runs queue limit` 명령으로 한도를 늘리세요.",
		],
	] as const)("explains local and server working limits immediately in %s", (lang, local, remote) => {
		setLang(lang);
		const { waitReason } = summary();
		expect(formatQueueWaitReason(waitReason, 0)).toBe(local);
		expect(formatQueueWaitReason(waitReason, 0, lang, { serverName: "build-box" })).toBe(remote);
	});

	it("prioritizes memory and load over the working limit", () => {
		const busy = { kind: "computer_busy", workingAgents: 4, maxWorking: 4, loadCritical: true } as const;
		const server = { serverName: "build-box" };
		const memory = { ...busy, memoryCritical: true };
		const load = { ...busy, memoryCritical: false };
		expect(formatQueueWaitReason(memory, 0)).toBe("Waits for free memory on this computer.");
		expect(formatQueueWaitReason(memory, 0, "en", server)).toBe("Waits for free memory on build-box.");
		expect(formatQueueWaitReason(load, 0)).toBe("Waits until this computer is less busy.");
		expect(formatQueueWaitReason(load, 0, "en", server)).toBe("Waits until build-box is less busy.");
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

		const checking = { kind: "start_blocked", code: "agent_spawn_provider_checking", fromLaunch: false } as const;
		expect(formatQueueWaitReason(checking, nowMs, "en")).toBe("Waits while Dure checks accounts.");
		for (const canStartNow of [true, false])
			expect(canStartQueuedItemNow(summary({ waitReason: checking, canStartNow }))).toBe(canStartNow);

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

		const kind = { ...restore, start: { ...restore.start, workLevel: { kind: "easy" } } };
		expect(patchQueuedStartRestore(kind, { kind: "model", model: "one" }, "named").start.workLevel).toBeUndefined();
		expect(patchQueuedStartRestore(kind, { kind: "undo" }, "undo").start.workLevel).toEqual({ kind: "easy" });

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

		const undoPatched = patchQueuedStartRestore(
			restore,
			{ kind: "undo" },
			"fresh-key-0",
		);
		expect(undoPatched.start.permissionOverride).toBe("auto_edit");

		const modelPatched = patchQueuedStartRestore(
			restore,
			{ kind: "model", model: "opus" },
			"fresh-key-2",
		);
		expect(modelPatched.start.model).toBe("opus");
		expect(modelPatched.start.effort).toBeUndefined();
		expect(modelPatched.start.permissionOverride).toBe("auto_edit");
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
		expect(permissionPatched.permissionInherited).toBeUndefined();

		// When the original row inherited its permission, Undo / account / model send
		// permissionInherited: true back; Choose permission… never sends it.
		const inheritedRestore: QueuedStartRestore = {
			...restore,
			permissionInherited: true,
		};
		expect(
			patchQueuedStartRestore(inheritedRestore, { kind: "undo" }, "k-u")
				.permissionInherited,
		).toBe(true);
		expect(
			patchQueuedStartRestore(
				inheritedRestore,
				{
					kind: "account",
					executionProfile: { kind: "provider_default" },
				},
				"k-a",
			).permissionInherited,
		).toBe(true);
		expect(
			patchQueuedStartRestore(
				inheritedRestore,
				{ kind: "model", model: "opus" },
				"k-m",
			).permissionInherited,
		).toBe(true);
		expect(
			patchQueuedStartRestore(
				inheritedRestore,
				{ kind: "permission", permission: "inherit" },
				"k-p1",
			).permissionInherited,
		).toBeUndefined();
		expect(
			patchQueuedStartRestore(
				inheritedRestore,
				{ kind: "permission", permission: "bypass_approvals" },
				"k-p2",
			).permissionInherited,
		).toBeUndefined();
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

	it("groups queued entries by place with local first and headings only when multiple places wait", () => {
		const local1 = {
			key: queueItemKey("local", "q-1"),
			profileId: "local",
			item: summary({ queueId: "q-1", position: 1 }),
		};
		const local2 = {
			key: queueItemKey("local", "q-2"),
			profileId: "local",
			item: summary({ queueId: "q-2", position: 2 }),
		};
		const remote1 = {
			key: queueItemKey("ssh-build-box", "q-s1"),
			profileId: "ssh-build-box",
			item: summary({ queueId: "q-s1", position: 1 }),
		};
		const remote2 = {
			key: queueItemKey("ssh-gpu-box", "q-g1"),
			profileId: "ssh-gpu-box",
			item: summary({ queueId: "q-g1", position: 1 }),
		};
		const serverNameOf = (entry: { profileId: string }) =>
			entry.profileId === "ssh-build-box"
				? "build-box"
				: entry.profileId === "ssh-gpu-box"
					? "gpu-box"
					: null;

		expect(groupQueuedWorkEntries([], serverNameOf)).toEqual([]);
		expect(groupQueuedWorkEntries([local1, local2], serverNameOf)).toEqual([
			{ profileId: "local", heading: null, entries: [local1, local2] },
		]);
		expect(groupQueuedWorkEntries([remote1], serverNameOf)).toEqual([
			{ profileId: "ssh-build-box", heading: null, entries: [remote1] },
		]);
		expect(
			groupQueuedWorkEntries([remote1, local1, local2], serverNameOf),
		).toEqual([
			{ profileId: "local", heading: null, entries: [local1, local2] },
			{
				profileId: "ssh-build-box",
				heading: "build-box",
				entries: [remote1],
			},
		]);
		expect(
			groupQueuedWorkEntries([remote1, remote2], serverNameOf),
		).toEqual([
			{
				profileId: "ssh-build-box",
				heading: "build-box",
				entries: [remote1],
			},
			{
				profileId: "ssh-gpu-box",
				heading: "gpu-box",
				entries: [remote2],
			},
		]);
	});
});
