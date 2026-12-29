import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type {
	QueuedStartDetail,
	QueuedStartRestore,
	QueuedStartSummary,
} from "@/lib/ipc/dureAgentStartQueue";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { queueItemKey, type QueuedWorkEntry } from "./workStartQueue";
import { useWorkStartQueueStore } from "./workStartQueueStore";

const mocks = vi.hoisted(() => ({
	enqueueAgentStart: vi.fn(),
	listQueuedAgentStarts: vi.fn(),
	removeQueuedAgentStart: vi.fn(),
	reorderQueuedAgentStart: vi.fn(),
	startQueuedAgentNow: vi.fn(),
	refreshWorkStartQueue: vi.fn(),
	showToast: vi.fn(),
	showErrorToast: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAgentStartQueue", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAgentStartQueue")>()),
	enqueueAgentStart: mocks.enqueueAgentStart,
	listQueuedAgentStarts: mocks.listQueuedAgentStarts,
	removeQueuedAgentStart: mocks.removeQueuedAgentStart,
	reorderQueuedAgentStart: mocks.reorderQueuedAgentStart,
	startQueuedAgentNow: mocks.startQueuedAgentNow,
}));
vi.mock("./workStartQueueRuntime", () => ({
	refreshWorkStartQueue: mocks.refreshWorkStartQueue,
}));
vi.mock("@/lib/toast", () => ({
	showToast: mocks.showToast,
	showErrorToast: mocks.showErrorToast,
}));

import {
	removeQueuedWorkItemWithUndo,
	replaceQueuedWorkItemField,
	startQueuedWorkItemNow,
} from "./workStartQueueActions";

const route = testDureBackendRouteAuthority("local", "gen-1", "local");

const restore: QueuedStartRestore = {
	start: {
		schemaVersion: 1,
		idempotencyKey: "old-key",
		note: "Run smoke suite",
		place: { kind: "no_project" },
		providerId: "claude",
	},
	permissionInherited: true,
	source: "desktop_or_cli",
	notify: null,
	noRecovery: false,
	ephemeral: false,
};

const summary: QueuedStartSummary = {
	queueId: "queue-1",
	idempotencyKey: "old-key",
	position: 1,
	title: "Run smoke suite",
	projectName: "dure",
	providerId: "claude",
	accountName: "Work",
	model: null,
	effort: null,
	permissionMode: null,
	notePreview: "Run smoke suite",
	createdAtMs: 1_000,
	updatedAtMs: 1_000,
	waitReason: null,
	canStartNow: true,
	unreadable: false,
};

const entry: QueuedWorkEntry = {
	key: queueItemKey("local", summary.queueId),
	profileId: "local",
	item: summary,
};

beforeEach(() => {
	vi.clearAllMocks();
	useWorkStartQueueStore.getState().setProfileSnapshot("local", {
		supported: true,
		items: [summary],
		room: null,
		routeAuthority: route,
	});
});

afterEach(() => {
	useWorkStartQueueStore.getState().reset();
});

describe("workStartQueueActions", () => {
	it("removes an item and offers a single-fire Undo toast that re-enqueues the saved task", async () => {
		mocks.removeQueuedAgentStart.mockResolvedValue({
			queueId: "queue-1",
			removed: summary,
			restore,
			routeAuthority: route,
		});
		mocks.enqueueAgentStart.mockResolvedValue({
			kind: "queued",
			item: { ...summary, queueId: "queue-restored", position: 2 },
			room: {
				workingAgents: 4,
				maxWorking: 4,
				configuredMaxWorking: null,
				autoMaxWorking: 4,
				loadLevel: "normal",
				memoryLevel: "normal",
			},
			routeAuthority: route,
		});
		mocks.reorderQueuedAgentStart.mockResolvedValue({
			queueId: "queue-restored",
			position: 1,
			items: [summary],
			routeAuthority: route,
		});

		const removed = await removeQueuedWorkItemWithUndo(entry);
		expect(removed).toBe(true);
		expect(mocks.showToast).toHaveBeenCalledTimes(1);
		const [, options] = mocks.showToast.mock.calls[0];
		expect(options.action.label).toBe(t("work.queue.undo"));

		// Clicking Undo twice only enqueues once.
		options.action.run();
		options.action.run();
		await vi.waitFor(() =>
			expect(mocks.enqueueAgentStart).toHaveBeenCalledTimes(1),
		);
		await vi.waitFor(() =>
			expect(mocks.reorderQueuedAgentStart).toHaveBeenCalledWith(
				"local",
				"queue-restored",
				"first",
				route,
			),
		);
	});

	it("enqueues replacement BEFORE removing old item during field recovery and keeps old item if enqueue fails", async () => {
		const detail: QueuedStartDetail = {
			...summary,
			note: "Run smoke suite",
			restore,
		};

		mocks.enqueueAgentStart.mockRejectedValueOnce(new Error("queue full"));
		const failed = await replaceQueuedWorkItemField("local", detail, {
			kind: "model",
			model: "opus",
		});
		expect(failed).toBeNull();
		expect(mocks.removeQueuedAgentStart).not.toHaveBeenCalled();
		expect(mocks.showErrorToast).toHaveBeenCalledWith("queue full");

		// On success, enqueue runs first, then old row is removed, and new key is selected.
		const callOrder: string[] = [];
		mocks.enqueueAgentStart.mockImplementationOnce(async () => {
			callOrder.push("enqueue");
			return {
				kind: "queued",
				item: { ...summary, queueId: "queue-2", position: 1 },
				room: {
					workingAgents: 4,
					maxWorking: 4,
					configuredMaxWorking: null,
					autoMaxWorking: 4,
					loadLevel: "normal",
					memoryLevel: "normal",
				},
				routeAuthority: route,
			};
		});
		mocks.removeQueuedAgentStart.mockImplementationOnce(async () => {
			callOrder.push("remove");
			return {
				queueId: "queue-1",
				removed: summary,
				restore,
				routeAuthority: route,
			};
		});

		mocks.listQueuedAgentStarts.mockResolvedValueOnce({
			items: [{ ...summary, queueId: "queue-2", position: 1, model: "opus" }],
			room: {
				workingAgents: 4,
				maxWorking: 4,
				configuredMaxWorking: null,
				autoMaxWorking: 4,
				loadLevel: "normal",
				memoryLevel: "normal",
			},
			routeAuthority: route,
		});

		const replacedId = await replaceQueuedWorkItemField("local", detail, {
			kind: "model",
			model: "opus",
		});
		expect(replacedId).toBe("queue-2");
		expect(callOrder).toEqual(["enqueue", "remove"]);
		expect(useWorkStartQueueStore.getState().selectedKey).toBe(
			queueItemKey("local", "queue-2"),
		);
		expect(
			useWorkStartQueueStore.getState().byProfile.local?.items[0]?.queueId,
		).toBe("queue-2");
		expect(mocks.showToast).toHaveBeenCalledWith(
			t("work.queue.toast.modelChanged", { title: detail.title }),
		);
	});

	it("shows folder trust guidance instead of a started toast when Start now parks on folder trust", async () => {
		mocks.startQueuedAgentNow.mockResolvedValueOnce({
			queueId: "queue-1",
			alreadyStarted: false,
			started: {
				receipt: {
					state: "retry_required",
					recovery: {
						kind: "retry_required",
						error_code: "agent_spawn_waiting_for_folder_trust",
					},
				},
			},
			routeAuthority: route,
		});

		const ok = await startQueuedWorkItemNow(entry);
		expect(ok).toBe(true);
		expect(mocks.showToast).toHaveBeenCalledWith(t("work.new.folderWaits"));
	});
});
