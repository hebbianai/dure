import { describe, expect, it, vi } from "vitest";
import type { HubSessions } from "./allSessions";
import type { NewAnswer } from "./newAgent";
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

describe("workQueueController", () => {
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
});
