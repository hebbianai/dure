import { afterEach, describe, expect, it, vi } from "vitest";
import type { HubSessions } from "./allSessions";
import type { NewAnswer } from "./newAgent";
import { loadSettingsPreferences, saveSettingsPreferences } from "./settingsPreferences";
import { QUEUE_CAPABILITY, type PhoneQueuedStartSummary } from "./workQueue";
import {
	createWorkQueueController,
	QUEUE_UNDO_TOAST_MS,
	type WorkQueuePorts,
} from "./workQueueController";

const ROOM = {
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
		effort: null,
		permissionMode: "require_approvals",
		notePreview: "Check edge cases",
		createdAtMs: 1_700_000_000_000,
		updatedAtMs: 1_700_000_000_000,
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

function makeHub(
	hubId: string,
	hubLabel: string,
	options: { reachable?: boolean; queue?: boolean } = {},
): HubSessions {
	return {
		hubId,
		hubLabel,
		reachable: options.reachable ?? true,
		sessions: [],
		agentSpawn: {
			version: 1,
			capabilities:
				options.queue === false
					? ["agent_spawn.start.v1"]
					: ["agent_spawn.start.v1", QUEUE_CAPABILITY],
		},
	};
}

function ok<T>(result: T): NewAnswer<T> {
	return { hub_agent_spawn_version: 1, result };
}

function err(code: string, message: string, details?: unknown): NewAnswer<never> {
	return {
		hub_agent_spawn_version: 1,
		error: { code, message, details, disposition: "terminal" },
	};
}

async function flush(): Promise<void> {
	await Promise.resolve();
	await Promise.resolve();
	await Promise.resolve();
}

afterEach(() => {
	saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
});

describe("workQueueController", () => {
	it.each([
		["en", "Settings › Agents on Studio.", "on build-box with `dure runs queue limit`."],
		["ko", "Studio의 설정 › 에이전트에서 한도를 늘리세요.", "build-box에서 `dure runs queue limit` 명령으로 한도를 늘리세요."],
	] as const)("uses each hub's working-limit advice when Start now is blocked in %s", async (language, local, remote) => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language });
		const item = makeItem();
		const error = vi.fn();
		const ctrl = createWorkQueueController({
			list: async () => ok({ schemaVersion: 1, items: [item], room: ROOM }),
			get: vi.fn(),
			startNow: async () => err("agent_start_queue_start_blocked", "Blocked", { waitReason: item.waitReason }),
			reorder: vi.fn(),
			remove: vi.fn(),
			undo: vi.fn(),
			refreshHubs: vi.fn(),
			showFolderQuestion: vi.fn(),
			report: vi.fn(),
			error,
			changed: vi.fn(),
		});
		const hubs = [
			makeHub("desktop", "Studio"),
			{ ...makeHub("server", "build-box"), account: { user: "dev", host_key_fingerprints: ["key"] } },
		];
		ctrl.observe(hubs, {});
		await flush();
		const [desktop, server] = ctrl.entries(hubs, {});
		expect(desktop.isServer).toBe(false);
		expect(server.isServer).toBe(true);
		expect(await ctrl.startNow(desktop)).toBe(false);
		expect(error).toHaveBeenLastCalledWith(expect.stringContaining(local));
		expect(await ctrl.startNow(server)).toBe(false);
		expect(error).toHaveBeenLastCalledWith(expect.stringContaining(remote));
	});

	it("polls only hubs advertising agent_spawn.queue.v1 and keeps last snapshot when offline", async () => {
		const item = makeItem();
		const list = vi.fn(async () => ok({ schemaVersion: 1, items: [item], room: ROOM }));
		let clock = 10_000;
		const changed = vi.fn();
		const ctrl = createWorkQueueController({
			list,
			get: vi.fn(),
			startNow: vi.fn(),
			reorder: vi.fn(),
			remove: vi.fn(),
			undo: vi.fn(),
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report: vi.fn(),
			error: vi.fn(),
			changed,
			now: () => clock,
		});

		const oldHub = makeHub("old", "Old Mac", { queue: false });
		const newHub = makeHub("new", "Studio", { queue: true });
		ctrl.observe([oldHub, newHub], {});
		await flush();

		expect(list).toHaveBeenCalledTimes(1);
		expect(list).toHaveBeenCalledWith("new", { schemaVersion: 1 });
		expect(ctrl.entries([oldHub, newHub], {})).toHaveLength(1);
		expect(ctrl.entries([oldHub, newHub], {})[0].reachable).toBe(true);

		// When the hub goes offline, its last waiting snapshot stays visible (marked unreachable).
		clock += 5_000;
		const offlineNew = makeHub("new", "Studio", { reachable: false, queue: true });
		ctrl.observe([oldHub, offlineNew], { new: "hub_unreachable" });
		await flush();
		expect(list).toHaveBeenCalledTimes(1);
		const offlineEntries = ctrl.entries([oldHub, offlineNew], { new: "hub_unreachable" });
		expect(offlineEntries).toHaveLength(1);
		expect(offlineEntries[0].reachable).toBe(false);
	});

	it("opens folder trust question when Start now parks for folder trust and blocks double taps", async () => {
		const item = makeItem({
			waitReason: { kind: "folder_unavailable", trustRequired: true, fromLaunch: true },
		});
		let resolveStart!: (answer: NewAnswer<unknown>) => void;
		const startNow = vi.fn(
			() =>
				new Promise<NewAnswer<unknown>>((resolve) => {
					resolveStart = resolve;
				}),
		);
		const showFolderQuestion = vi.fn();
		const report = vi.fn();
		const refreshHubs = vi.fn(async () => {});
		const ctrl = createWorkQueueController({
			list: vi.fn(async () => ok({ schemaVersion: 1, items: [item], room: ROOM })),
			get: vi.fn(async () => ok({ schemaVersion: 1, item: { ...item, note: "Full note" }, room: ROOM })),
			startNow,
			reorder: vi.fn(),
			remove: vi.fn(),
			undo: vi.fn(),
			refreshHubs,
			showFolderQuestion,
			report,
			error: vi.fn(),
			changed: vi.fn(),
		});
		const hub = makeHub("hub-1", "MacBook Pro");
		ctrl.observe([hub], {});
		await flush();

		const [entry] = ctrl.entries([hub], {});
		const first = ctrl.startNow(entry);
		const second = ctrl.startNow(entry);
		expect(startNow).toHaveBeenCalledTimes(1);

		resolveStart(
			ok({
				schemaVersion: 1,
				queueId: "queue-1",
				alreadyStarted: false,
				agentId: "agent-1",
				operationId: "op-trust-7",
				folderQuestion: "op-trust-7",
			}),
		);
		expect(await first).toBe(true);
		expect(await second).toBe(false);
		expect(showFolderQuestion).toHaveBeenCalledWith("hub-1", "op-trust-7");
		expect(refreshHubs).toHaveBeenCalledTimes(1);
		expect(report).toHaveBeenCalled();
	});

	it("preserves failed Undo with the exact same idempotencyKey and undoToken across retries", async () => {
		const item = makeItem();
		const remove = vi.fn(async () =>
			ok({
				schemaVersion: 1,
				queueId: "queue-1",
				removed: { ...item, position: 0 },
				undoToken: "undo-secret-1",
			}),
		);
		const undo = vi
			.fn<WorkQueuePorts["undo"]>()
			.mockRejectedValueOnce(new Error("hub_unreachable"))
			.mockResolvedValueOnce(ok({ schemaVersion: 1, item, room: ROOM }));
		const report = vi.fn();
		const error = vi.fn();
		const ctrl = createWorkQueueController({
			list: vi.fn(async () => ok({ schemaVersion: 1, items: [item], room: ROOM })),
			get: vi.fn(),
			startNow: vi.fn(),
			reorder: vi.fn(),
			remove,
			undo,
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report,
			error,
			changed: vi.fn(),
			createActionId: () => "stable-undo-key-1",
		});
		const hub = makeHub("hub-1", "Studio");
		ctrl.observe([hub], {});
		await flush();

		const [entry] = ctrl.entries([hub], {});
		expect(await ctrl.remove(entry)).toBe(true);
		expect(report).toHaveBeenCalledTimes(1);
		const [toastNotice, duration] = report.mock.calls[0];
		expect(duration).toBe(QUEUE_UNDO_TOAST_MS);
		expect(typeof toastNotice).toBe("object");

		// Trigger Undo from the toast -> first attempt fails transiently.
		(toastNotice as { action: { run: () => void } }).action.run();
		await flush();
		expect(ctrl.pendingUndos()).toHaveLength(1);
		expect(ctrl.pendingUndos()[0]).toMatchObject({
			id: "stable-undo-key-1",
			undoToken: "undo-secret-1",
			title: "Audit invoice exports",
		});
		expect(error).toHaveBeenCalledTimes(1);

		// Retry uses the exact same idempotencyKey and undoToken, then clears pendingUndos.
		expect(await ctrl.retryUndo("stable-undo-key-1")).toBe(true);
		expect(undo).toHaveBeenCalledTimes(2);
		expect(undo.mock.calls[0]).toEqual([
			"hub-1",
			{ schemaVersion: 1, idempotencyKey: "stable-undo-key-1", undoToken: "undo-secret-1" },
		]);
		expect(undo.mock.calls[1]).toEqual([
			"hub-1",
			{ schemaVersion: 1, idempotencyKey: "stable-undo-key-1", undoToken: "undo-secret-1" },
		]);
		expect(ctrl.pendingUndos()).toHaveLength(0);
	});

	it("clears expired pending Undo cleanly when the hub says undo expired", async () => {
		const item = makeItem();
		const remove = vi.fn(async () =>
			ok({
				schemaVersion: 1,
				queueId: "queue-1",
				removed: { ...item, position: 0 },
				undoToken: "undo-expired-1",
			}),
		);
		const undo = vi.fn(async () =>
			err("agent_start_queue_not_found", "That undo is no longer available."),
		);
		const report = vi.fn();
		const error = vi.fn();
		const ctrl = createWorkQueueController({
			list: vi.fn(async () => ok({ schemaVersion: 1, items: [item], room: ROOM })),
			get: vi.fn(),
			startNow: vi.fn(),
			reorder: vi.fn(),
			remove,
			undo,
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report,
			error,
			changed: vi.fn(),
			createActionId: () => "undo-key-exp",
		});
		const hub = makeHub("hub-1", "MacBook Pro");
		ctrl.observe([hub], {});
		await flush();
		const [entry] = ctrl.entries([hub], {});
		await ctrl.remove(entry);
		const [toastNotice] = report.mock.calls[0];
		(toastNotice as { action: { run: () => void } }).action.run();
		await flush();
		expect(ctrl.pendingUndos()).toHaveLength(0);
		expect(error).toHaveBeenCalledWith(
			expect.stringContaining("MacBook Pro"),
		);
	});

	it("translates hub error codes locally instead of showing raw English error messages", async () => {
		const item = makeItem();
		const error = vi.fn();
		const get = vi.fn(async () =>
			err("backend_internal", "Raw English computer error"),
		);
		const startNow = vi
			.fn<WorkQueuePorts["startNow"]>()
			.mockResolvedValueOnce(
				err("agent_start_queue_not_found", "That queued item is no longer waiting in line."),
			)
			.mockResolvedValueOnce(
				err("agent_start_queue_starting", "That queued item is already starting."),
			)
			.mockResolvedValueOnce(
				err("some_other_code", "Opaque English backend text"),
			);
		const reorder = vi.fn(async () =>
			err("agent_start_queue_not_found", "That queued item is no longer waiting in line."),
		);
		const remove = vi.fn(async () =>
			err("agent_start_queue_starting", "That queued item is already starting."),
		);
		const ctrl = createWorkQueueController({
			list: vi.fn(async () => ok({ schemaVersion: 1, items: [item], room: ROOM })),
			get,
			startNow,
			reorder,
			remove,
			undo: vi.fn(),
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report: vi.fn(),
			error,
			changed: vi.fn(),
		});
		const hub = makeHub("hub-1", "MacBook Pro");
		ctrl.observe([hub], {});
		await flush();
		const [entry] = ctrl.entries([hub], {});

		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "ko" });
		ctrl.openDetail(entry.key);
		await flush();
		expect(ctrl.openDetailModel()?.detailError).toBe("전체 작업 내용을 불러오지 못했습니다.");

		await ctrl.startNow(entry);
		await ctrl.startNow(entry);
		await ctrl.startNow(entry);
		expect(error.mock.calls.map(([msg]) => msg)).toEqual([
			"이 작업은 더 이상 대기 중이 아닙니다.",
			"이미 시작하는 중입니다.",
			"MacBook Pro의 대기열을 업데이트하지 못했습니다.",
		]);

		error.mockClear();
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		await ctrl.reorder(entry, "up");
		await ctrl.remove(entry);
		expect(error.mock.calls.map(([msg]) => msg)).toEqual([
			"This isn't waiting in line anymore.",
			"This is already starting.",
		]);
	});

	it("keeps a lost Take out answer recoverable via Try again so Undo is never lost", async () => {
		const item = makeItem();
		const list = vi
			.fn<WorkQueuePorts["list"]>()
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [item], room: ROOM }))
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [], room: ROOM }))
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [], room: ROOM }))
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [item], room: ROOM }));
		const remove = vi
			.fn<WorkQueuePorts["remove"]>()
			.mockRejectedValueOnce(new Error("hub_unreachable"))
			.mockResolvedValueOnce(
				ok({
					schemaVersion: 1,
					queueId: "queue-1",
					removed: { ...item, position: 0 },
					undoToken: "undo-recovered-1",
				}),
			);
		const undo = vi.fn(async () => ok({ schemaVersion: 1, item, room: ROOM }));
		const report = vi.fn();
		const error = vi.fn();
		const ctrl = createWorkQueueController({
			list,
			get: vi.fn(),
			startNow: vi.fn(),
			reorder: vi.fn(),
			remove,
			undo,
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report,
			error,
			changed: vi.fn(),
			createActionId: () => "undo-key-after-retry",
		});
		const hub = makeHub("hub-1", "MacBook Pro");
		ctrl.observe([hub], {});
		await flush();
		const [entry] = ctrl.entries([hub], {});

		// First Take out loses its answer while the computer already removed the item.
		expect(await ctrl.remove(entry)).toBe(false);
		await flush();
		expect(ctrl.entries([hub], {})).toHaveLength(0);
		expect(ctrl.pendingUndos()).toHaveLength(1);
		expect(ctrl.pendingUndos()[0]).toMatchObject({
			id: entry.key,
			kind: "remove",
			queueId: "queue-1",
			title: "Audit invoice exports",
		});
		expect(error).toHaveBeenCalledWith(
			expect.objectContaining({
				action: expect.objectContaining({ label: "Try again" }),
			}),
		);

		// Retrying receives the same removal answer + undoToken and offers Undo.
		expect(await ctrl.retryUndo(entry.key)).toBe(true);
		expect(ctrl.pendingUndos()).toHaveLength(0);
		expect(report).toHaveBeenCalledTimes(1);
		const [toastNotice] = report.mock.calls[0];
		(toastNotice as { action: { run: () => void } }).action.run();
		await flush();
		expect(undo).toHaveBeenCalledWith("hub-1", {
			schemaVersion: 1,
			idempotencyKey: "undo-key-after-retry",
			undoToken: "undo-recovered-1",
		});
	});

	it("checks the current list before reporting Undo expired after a lost reply and restart", async () => {
		const item = makeItem();
		const restoredItem = makeItem({
			queueId: "queue-restored",
			idempotencyKey: "undo-key-restarted",
		});
		const list = vi
			.fn<WorkQueuePorts["list"]>()
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [item], room: ROOM }))
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [], room: ROOM }))
			.mockResolvedValueOnce(ok({ schemaVersion: 1, items: [restoredItem], room: ROOM }));
		const remove = vi.fn(async () =>
			ok({
				schemaVersion: 1,
				queueId: "queue-1",
				removed: { ...item, position: 0 },
				undoToken: "undo-tok-1",
			}),
		);
		const undo = vi.fn(async () =>
			err("agent_start_queue_not_found", "That undo is no longer available."),
		);
		const report = vi.fn();
		const error = vi.fn();
		const ctrl = createWorkQueueController({
			list,
			get: vi.fn(),
			startNow: vi.fn(),
			reorder: vi.fn(),
			remove,
			undo,
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report,
			error,
			changed: vi.fn(),
			createActionId: () => "undo-key-restarted",
		});
		const hub = makeHub("hub-1", "MacBook Pro");
		ctrl.observe([hub], {});
		await flush();
		const [entry] = ctrl.entries([hub], {});
		await ctrl.remove(entry);
		const [toastNotice] = report.mock.calls[0];
		report.mockClear();

		(toastNotice as { action: { run: () => void } }).action.run();
		await flush();
		expect(ctrl.pendingUndos()).toHaveLength(0);
		expect(error).not.toHaveBeenCalled();
		expect(report).toHaveBeenCalledWith("Put back in line: Audit invoice exports");
	});

	it("ignores older in-flight list reads after remove or reorder and reads once more", async () => {
		const first = makeItem({ queueId: "queue-1", position: 1, title: "First" });
		const second = makeItem({ queueId: "queue-2", position: 2, title: "Second" });
		let resolveSlowRead!: (answer: NewAnswer<unknown>) => void;
		let listCalls = 0;
		const list = vi.fn<WorkQueuePorts["list"]>(() => {
			listCalls += 1;
			if (listCalls === 1) {
				return Promise.resolve(ok({ schemaVersion: 1, items: [first, second], room: ROOM }));
			}
			if (listCalls === 2) {
				return new Promise((resolve) => {
					resolveSlowRead = resolve;
				});
			}
			if (listCalls === 3) {
				return Promise.resolve(
					ok({
						schemaVersion: 1,
						items: [{ ...second, position: 1 }, { ...first, position: 2 }],
						room: ROOM,
					}),
				);
			}
			return Promise.resolve(
				ok({
					schemaVersion: 1,
					items: [{ ...first, position: 1 }],
					room: ROOM,
				}),
			);
		});
		const reorder = vi.fn(async () =>
			ok({
				schemaVersion: 1,
				queueId: "queue-2",
				position: 1,
				items: [{ ...second, position: 1 }, { ...first, position: 2 }],
			}),
		);
		const remove = vi.fn(async () =>
			ok({
				schemaVersion: 1,
				queueId: "queue-2",
				removed: { ...second, position: 0 },
				undoToken: "undo-tok-2",
			}),
		);
		let clock = 10_000;
		const ctrl = createWorkQueueController({
			list,
			get: vi.fn(),
			startNow: vi.fn(),
			reorder,
			remove,
			undo: vi.fn(),
			refreshHubs: vi.fn(async () => {}),
			showFolderQuestion: vi.fn(),
			report: vi.fn(),
			error: vi.fn(),
			changed: vi.fn(),
			now: () => clock,
		});
		const hub = makeHub("hub-1", "Studio");
		ctrl.observe([hub], {});
		await flush();
		expect(ctrl.entries([hub], {}).map((e) => e.item.queueId)).toEqual(["queue-1", "queue-2"]);

		// Start a slow poll (#2) while reordering item 2 to the front.
		clock += 2_000;
		ctrl.observe([hub], {});
		expect(listCalls).toBe(2);

		const secondEntry = ctrl.entries([hub], {})[1];
		expect(await ctrl.reorder(secondEntry, "up")).toBe(true);
		await flush();
		// A forced post-write read (#3) ran even while #2 was still in flight.
		expect(listCalls).toBe(3);
		expect(ctrl.entries([hub], {}).map((e) => e.item.queueId)).toEqual(["queue-2", "queue-1"]);

		// Now the older read (#2) finally arrives with the pre-reorder order: it must be ignored.
		resolveSlowRead(ok({ schemaVersion: 1, items: [first, second], room: ROOM }));
		await flush();
		expect(ctrl.entries([hub], {}).map((e) => e.item.queueId)).toEqual(["queue-2", "queue-1"]);

		// Removing item 2 also reads fresh (#4) and never resurrects the removed row.
		const movedSecond = ctrl.entries([hub], {})[0];
		expect(await ctrl.remove(movedSecond)).toBe(true);
		await flush();
		expect(listCalls).toBe(4);
		expect(ctrl.entries([hub], {}).map((e) => e.item.queueId)).toEqual(["queue-1"]);
	});
});
