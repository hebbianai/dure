import { afterEach, describe, expect, it } from "vitest";
import { loadSettingsPreferences, saveSettingsPreferences } from "./settingsPreferences";
import {
	canStartPhoneQueuedItemNow,
	formatPhoneQueueWaitReason,
	groupPhoneQueuedEntries,
	hubOffersQueue,
	isPhoneQueueWarningReason,
	parsePhoneQueueDetail,
	parsePhoneQueueList,
	parsePhoneQueueRemove,
	parsePhoneQueueReorder,
	parsePhoneQueueStartNow,
	parsePhoneQueueUndo,
	phoneQueueKey,
	phoneQueueMatchesSearch,
	phoneQueueProviderLabel,
	QUEUE_CAPABILITY,
	type PhoneQueuedEntry,
	type PhoneQueuedStartSummary,
} from "./workQueue";

const BASE_ROOM = {
	workingAgents: 4,
	maxWorking: 4,
	configuredMaxWorking: null,
	autoMaxWorking: 4,
	loadLevel: "normal",
	memoryLevel: "normal",
};

function makeItem(
	overrides: Partial<PhoneQueuedStartSummary> = {},
): PhoneQueuedStartSummary {
	return {
		queueId: "queue-1",
		idempotencyKey: "key-1",
		position: 1,
		title: "Audit invoice exports",
		projectName: "Billing",
		providerId: "claude",
		accountName: "Work",
		model: "claude-sonnet-4-5",
		effort: "medium",
		permissionMode: "require_approvals",
		notePreview: "Check invoice export edge cases",
		createdAtMs: Date.UTC(2026, 11, 29, 5, 12),
		updatedAtMs: Date.UTC(2026, 11, 29, 5, 12),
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

function makeEntry(
	overrides: Partial<PhoneQueuedEntry> = {},
	itemOverrides: Partial<PhoneQueuedStartSummary> = {},
): PhoneQueuedEntry {
	const item = makeItem(itemOverrides);
	const hubId = overrides.hubId ?? "hub-mac";
	return {
		key: phoneQueueKey(hubId, item.queueId),
		hubId,
		computer: overrides.computer ?? "MacBook Pro",
		reachable: overrides.reachable ?? true,
		item,
		...overrides,
	};
}

afterEach(() => {
	saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
});

describe("workQueue", () => {
	it("detects queue capability additively without breaking older hubs", () => {
		expect(hubOffersQueue(undefined)).toBe(false);
		expect(hubOffersQueue({ agentSpawn: { version: 1, capabilities: ["agent_spawn.start.v1"] } })).toBe(false);
		expect(
			hubOffersQueue({
				agentSpawn: { version: 1, capabilities: ["agent_spawn.start.v1", QUEUE_CAPABILITY] },
			}),
		).toBe(true);
	});

	it("parses list, detail, start_now, reorder, remove, and undo responses strictly", () => {
		const summary = makeItem();
		const listed = parsePhoneQueueList({
			schemaVersion: 1,
			items: [summary],
			room: BASE_ROOM,
		});
		expect(listed.items).toHaveLength(1);
		expect(listed.items[0].queueId).toBe("queue-1");

		const detail = parsePhoneQueueDetail({
			schemaVersion: 1,
			item: { ...summary, note: "Full prompt body" },
			room: BASE_ROOM,
		});
		expect(detail.item.note).toBe("Full prompt body");

		const started = parsePhoneQueueStartNow({
			schemaVersion: 1,
			queueId: "queue-1",
			alreadyStarted: false,
			agentId: "agent-9",
			operationId: "op-9",
			folderQuestion: "op-9",
		});
		expect(started.folderQuestion).toBe("op-9");

		const reordered = parsePhoneQueueReorder({
			schemaVersion: 1,
			queueId: "queue-1",
			position: 1,
			items: [summary],
		});
		expect(reordered.position).toBe(1);

		const removed = parsePhoneQueueRemove({
			schemaVersion: 1,
			queueId: "queue-1",
			removed: { ...summary, position: 0 },
			undoToken: "undo-abc",
		});
		expect(removed.undoToken).toBe("undo-abc");

		const undone = parsePhoneQueueUndo({
			schemaVersion: 1,
			item: summary,
			room: BASE_ROOM,
		});
		expect(undone.kind).toBe("queued");

		const already = parsePhoneQueueUndo({
			schemaVersion: 1,
			alreadyStarted: true,
			queueId: "queue-1",
			agentId: "agent-1",
			operationId: "op-1",
		});
		expect(already.kind).toBe("already_started");

		expect(() => parsePhoneQueueList({ schemaVersion: 2, items: [], room: BASE_ROOM })).toThrow();
	});

	it("names the paired computer in every computer-scoped wait reason (never 'this computer')", () => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		const now = Date.UTC(2026, 11, 29, 6, 0);
		const busy = formatPhoneQueueWaitReason(
			{ kind: "computer_busy", workingAgents: 4, maxWorking: 4, loadCritical: false, memoryCritical: false },
			"Studio",
			now,
			"claude",
			"en",
		);
		expect(busy).toBe(
			"Waits for room on Studio (4 of 4 working). Press Start now, or raise the limit in Settings › Agents on Studio.",
		);
		expect(busy.toLowerCase()).not.toContain("this computer");

		const memory = formatPhoneQueueWaitReason(
			{ kind: "computer_busy", workingAgents: 2, maxWorking: 4, loadCritical: false, memoryCritical: true },
			"Studio",
			now,
			"claude",
			"en",
		);
		expect(memory).toBe("Waits for free memory on Studio.");

		const missing = formatPhoneQueueWaitReason(
			{ kind: "folder_unavailable", trustRequired: false, fromLaunch: false },
			"MacBook Pro",
			now,
			"codex",
			"en",
		);
		expect(missing).toContain("MacBook Pro");
		expect(missing.toLowerCase()).not.toContain("this computer");

		const removed = formatPhoneQueueWaitReason(
			{ kind: "account_removed", providerId: "claude", accountName: "Work", fromLaunch: false },
			"MacBook Pro",
			now,
			"claude",
			"en",
		);
		expect(removed).toBe("The account Work was removed. Change it in Dure on MacBook Pro.");

		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "ko" });
		const busyKo = formatPhoneQueueWaitReason(
			{ kind: "computer_busy", workingAgents: 4, maxWorking: 4, loadCritical: false, memoryCritical: false },
			"Studio",
			now,
			"claude",
			"ko",
		);
		expect(busyKo).toBe(
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 Studio의 설정 › 에이전트에서 한도를 늘리세요.",
		);
	});

	it.each([
		[
			"en",
			"Waits for room on Studio (4 of 4 working).",
			"Waits for room on Studio (4 of 4 working). Press Start now, or raise the limit on Studio with `dure runs queue limit`.",
			"Waits for free memory on Studio.",
			"Waits until Studio is less busy.",
		],
		[
			"ko",
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중).",
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 Studio에서 `dure runs queue limit` 명령으로 한도를 늘리세요.",
			"Studio에 메모리 여유가 생길 때까지 기다립니다.",
			"Studio의 부하가 줄어들 때까지 기다립니다.",
		],
	] as const)("gives the server command only for working limits in %s", (language, rowShort, limit, memory, load) => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language });
		const busy = { kind: "computer_busy", workingAgents: 4, maxWorking: 4, loadCritical: true } as const;
		expect(formatPhoneQueueWaitReason(makeItem().waitReason, "Studio", 0, "claude", language, true)).toBe(limit);
		for (const isServer of [false, true]) {
			expect(formatPhoneQueueWaitReason(makeItem().waitReason, "Studio", 0, "claude", language, isServer, "row")).toBe(rowShort);
			expect(formatPhoneQueueWaitReason({ ...busy, memoryCritical: true }, "Studio", 0, "claude", language, isServer)).toBe(memory);
			expect(formatPhoneQueueWaitReason({ ...busy, memoryCritical: false }, "Studio", 0, "claude", language, isServer)).toBe(load);
		}
	});

	it("uses account wording rather than login in both languages and marks every action-needed wait reason as warning", () => {
		const now = Date.UTC(2026, 11, 29, 6, 0);
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		expect(
			formatPhoneQueueWaitReason(
				{ kind: "usage_limit", providerId: null, accountName: null, resetsAtMs: null, fromLaunch: false },
				"Studio",
				now,
				null,
				"en",
			),
		).toBe("This account is at its limit.");
		expect(
			formatPhoneQueueWaitReason(
				{ kind: "usage_limit", providerId: null, accountName: null, resetsAtMs: now + 3_600_000, fromLaunch: false },
				"Studio",
				now,
				null,
				"en",
			),
		).toMatch(/^This account is at its limit until .+\.$/);
		expect(
			formatPhoneQueueWaitReason(
				{ kind: "sign_in_required", providerId: null, accountName: null, fromLaunch: false },
				"Studio",
				now,
				null,
				"en",
			),
		).toBe("This account is signed out. Sign in again on Studio.");

		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "ko" });
		expect(
			formatPhoneQueueWaitReason(
				{ kind: "usage_limit", providerId: null, accountName: null, resetsAtMs: null, fromLaunch: false },
				"Studio",
				now,
				null,
				"ko",
			),
		).toBe("이 계정의 사용량 한도에 도달했습니다.");
		expect(
			formatPhoneQueueWaitReason(
				{ kind: "usage_limit", providerId: null, accountName: null, resetsAtMs: now + 3_600_000, fromLaunch: false },
				"Studio",
				now,
				null,
				"ko",
			),
		).toMatch(/^이 계정의 사용량 한도는 .+에 초기화됩니다\.$/);
		expect(
			formatPhoneQueueWaitReason(
				{ kind: "sign_in_required", providerId: null, accountName: null, fromLaunch: false },
				"Studio",
				now,
				null,
				"ko",
			),
		).toBe("이 계정의 로그인이 풀렸습니다. Studio에서 다시 로그인하세요.");

		// Action-needed reasons (including folder trust) get the warning tone;
		// self-resolving waits (computer busy, usage limit) stay quiet.
		expect(isPhoneQueueWarningReason({ kind: "account_removed", providerId: "claude", accountName: "Work", fromLaunch: false })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "permission_removed", providerId: "claude" })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "model_unavailable", providerId: "claude", model: "opus", fromLaunch: false })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "sign_in_required", providerId: "claude", accountName: "Work", fromLaunch: false })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "folder_unavailable", trustRequired: false, fromLaunch: false })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "folder_unavailable", trustRequired: true, fromLaunch: true })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "start_blocked", code: "launch_failed", fromLaunch: true })).toBe(true);
		expect(isPhoneQueueWarningReason({ kind: "computer_busy", workingAgents: 4, maxWorking: 4, loadCritical: false, memoryCritical: false })).toBe(false);
		expect(isPhoneQueueWarningReason({ kind: "usage_limit", providerId: "claude", accountName: "Work", resetsAtMs: null, fromLaunch: false })).toBe(false);
	});

	it("disables Start now on usage limits, removed settings, and unreadable rows", () => {
		expect(canStartPhoneQueuedItemNow(makeItem())).toBe(true);
		expect(
			canStartPhoneQueuedItemNow(
				makeItem({
					canStartNow: true,
					waitReason: {
						kind: "usage_limit",
						providerId: "claude",
						accountName: "Work",
						resetsAtMs: Date.now() + 3_600_000,
						fromLaunch: false,
					},
				}),
			),
		).toBe(false);
		expect(
			canStartPhoneQueuedItemNow(
				makeItem({
					canStartNow: true,
					waitReason: {
						kind: "account_removed",
						providerId: "claude",
						accountName: "Work",
						fromLaunch: false,
					},
				}),
			),
		).toBe(false);
		expect(
			canStartPhoneQueuedItemNow(
				makeItem({
					canStartNow: true,
					waitReason: { kind: "folder_unavailable", trustRequired: true, fromLaunch: true },
				}),
			),
		).toBe(true);
		expect(canStartPhoneQueuedItemNow(makeItem({ unreadable: true, canStartNow: true }))).toBe(false);
	});

	describe("a start that waits while the computer checks its accounts", () => {
		const checking = { kind: "start_blocked", code: "agent_spawn_provider_checking", fromLaunch: false } as const;
		const failedStart = { ...checking, fromLaunch: true } as const;

		it("reads as a wait that ends by itself, in both languages", () => {
			const now = Date.UTC(2026, 11, 30, 10, 0);
			saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
			expect(formatPhoneQueueWaitReason(checking, "Studio", now, "auto", "en")).toBe(
				"Waits while Dure on Studio checks accounts.",
			);
			saveSettingsPreferences({ ...loadSettingsPreferences(), language: "ko" });
			expect(formatPhoneQueueWaitReason(checking, "Studio", now, "auto", "ko")).toBe(
				"Studio의 Dure가 계정을 확인하는 동안 기다립니다.",
			);
			expect(isPhoneQueueWarningReason(checking)).toBe(false);
		});

		it("offers Start now only where the computer does", () => {
			expect(canStartPhoneQueuedItemNow(makeItem({ canStartNow: true, waitReason: checking }))).toBe(true);
			expect(canStartPhoneQueuedItemNow(makeItem({ canStartNow: false, waitReason: checking }))).toBe(false);
		});

		it("still says a start failed once it was launched, or for another reason", () => {
			const now = Date.UTC(2026, 11, 30, 10, 0);
			saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
			for (const reason of [failedStart, { ...checking, code: "agent_spawn_no_provider_room" }]) {
				expect(formatPhoneQueueWaitReason(reason, "Studio", now, "auto", "en")).toBe(
					"Couldn't start. Press Start now to try again, or take it out of line.",
				);
				expect(isPhoneQueueWarningReason(reason)).toBe(true);
			}
		});
	});

	it("names a start on Auto in the phone's language, not by its ID", () => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		expect(phoneQueueProviderLabel("auto")).toBe("Auto");
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "ko" });
		expect(phoneQueueProviderLabel("auto")).toBe("자동");
	});

	it("stays forward-compatible with unreadable entries, limits above 32, bad room payloads, and unknown wait reasons", () => {
		const valid = makeItem({ queueId: "queue-ok", position: 1, title: "Valid task" });
		const futureEntry = {
			queueId: "queue-future",
			position: 2,
			title: "Saved by newer Dure",
			createdAtMs: Date.UTC(2026, 11, 29, 5, 12),
			// missing notePreview / canStartNow / idempotencyKey
		};
		const listed = parsePhoneQueueList({
			schemaVersion: 1,
			items: [valid, { broken: true }, futureEntry],
			room: { ...BASE_ROOM, configuredMaxWorking: 64, maxWorking: 64 },
		});
		expect(listed.items).toHaveLength(2);
		expect(listed.items[0].queueId).toBe("queue-ok");
		expect(listed.items[1]).toMatchObject({
			queueId: "queue-future",
			title: "Saved by newer Dure",
			unreadable: true,
			canStartNow: false,
		});
		expect(listed.room?.configuredMaxWorking).toBe(64);

		// Unrecognized room shape must not refuse the waiting list.
		const badRoom = parsePhoneQueueList({
			schemaVersion: 1,
			items: [valid],
			room: { unexpected: "shape" },
		});
		expect(badRoom.items).toHaveLength(1);
		expect(badRoom.room).toBeNull();

		// Unknown future wait reason follows computer's canStartNow and says only that it waits.
		const unknownReason = { kind: "unknown" as const };
		expect(
			canStartPhoneQueuedItemNow(makeItem({ canStartNow: true, waitReason: unknownReason })),
		).toBe(true);
		expect(
			canStartPhoneQueuedItemNow(makeItem({ canStartNow: false, waitReason: unknownReason })),
		).toBe(false);
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		expect(
			formatPhoneQueueWaitReason(unknownReason, "Studio", Date.UTC(2026, 11, 29, 6, 0), "claude", "en"),
		).toBe("Waits to start.");
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "ko" });
		expect(
			formatPhoneQueueWaitReason(unknownReason, "Studio", Date.UTC(2026, 11, 29, 6, 0), "claude", "ko"),
		).toBe("시작을 기다립니다.");
	});

	it("groups by computer only when more than one paired computer has waiting starts", () => {
		const single = groupPhoneQueuedEntries([
			makeEntry({ hubId: "a", computer: "MacBook Pro" }, { queueId: "q1", position: 1 }),
			makeEntry({ hubId: "a", computer: "MacBook Pro" }, { queueId: "q2", position: 2 }),
		]);
		expect(single).toHaveLength(1);
		expect(single[0].heading).toBeNull();

		const multi = groupPhoneQueuedEntries([
			makeEntry({ hubId: "b", computer: "Studio" }, { queueId: "q3", position: 1 }),
			makeEntry({ hubId: "a", computer: "MacBook Pro" }, { queueId: "q1", position: 1 }),
		]);
		expect(multi.map((group) => group.heading)).toEqual(["MacBook Pro", "Studio"]);
	});

	it("matches Search by words and computer scope, excluding unrelated scopes", () => {
		const entry = makeEntry({ computer: "MacBook Pro" }, { title: "Audit invoice exports", projectName: "Billing" });
		expect(phoneQueueMatchesSearch(entry, { query: "invoice" })).toBe(true);
		expect(phoneQueueMatchesSearch(entry, { query: "billing macbook" })).toBe(true);
		expect(phoneQueueMatchesSearch(entry, { query: "", scope: { kind: "computer", label: "MacBook Pro" } })).toBe(true);
		expect(phoneQueueMatchesSearch(entry, { query: "", scope: { kind: "computer", label: "Studio" } })).toBe(false);
		expect(phoneQueueMatchesSearch(entry, { query: "invoice", scope: { kind: "waiting" } })).toBe(false);
	});
});
