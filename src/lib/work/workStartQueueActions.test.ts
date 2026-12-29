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
	discardPendingQueueRestore,
	removeQueuedWorkItemWithUndo,
	replaceQueuedWorkItemField,
	retryPendingQueueRestore,
	startQueuedWorkItemNow,
} from "./workStartQueueActions";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";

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
	it.each(["undo", "account"])(
		"keeps the removed issue on %s",
		async (action) => {
			const saved = { ...restore, issue: "8" };
			mocks.removeQueuedAgentStart.mockResolvedValueOnce({
				queueId: summary.queueId,
				removed: summary,
				restore: saved,
				routeAuthority: route,
			});
			mocks.enqueueAgentStart.mockResolvedValueOnce({
				kind: "queued",
				item: { ...summary, queueId: "queue-restored" },
				routeAuthority: route,
			});
			if (action === "undo") {
				await removeQueuedWorkItemWithUndo(entry);
				mocks.showToast.mock.calls[0][1].action.run();
				await vi.waitFor(() =>
					expect(mocks.enqueueAgentStart).toHaveBeenCalledTimes(1),
				);
			} else {
				const executionProfile = {
					kind: "credential_reference" as const,
					reference_id: "another-login",
					credential_generation: "gen-new",
				};
				await replaceQueuedWorkItemField(
					"local",
					{ ...summary, note: summary.notePreview, restore: saved },
					{ kind: "account", executionProfile },
				);
				expect(
					mocks.enqueueAgentStart.mock.calls[0][1].start.executionProfile,
				).toEqual(executionProfile);
			}
			const request = mocks.enqueueAgentStart.mock.calls[0][1];
			expect(request.issue).toBe("8");
			expect(request.start).not.toHaveProperty("issue");
		},
	);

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

	it("preserves task text on failed Undo and retries with the exact same idempotencyKey", async () => {
		mocks.removeQueuedAgentStart.mockResolvedValue({
			queueId: "queue-1",
			removed: summary,
			restore,
			routeAuthority: route,
		});
		mocks.enqueueAgentStart.mockRejectedValueOnce(
			new Error("connection dropped"),
		);

		await removeQueuedWorkItemWithUndo(entry);
		const [, undoToastOptions] = mocks.showToast.mock.calls[0];
		undoToastOptions.action.run();

		await vi.waitFor(() =>
			expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(1),
		);
		const saved = useWorkStartQueueStore.getState().pendingRestores[0];
		expect(saved.title).toBe(summary.title);
		expect(saved.restore.start.note).toBe("Run smoke suite");
		expect(saved.error).toBe("connection dropped");
		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			"connection dropped",
			expect.objectContaining({
				action: expect.objectContaining({ label: t("common.retry") }),
			}),
		);
		const firstKey = mocks.enqueueAgentStart.mock.calls[0][1].idempotencyKey;
		expect(saved.id).toBe(firstKey);

		// Retrying uses the exact same idempotencyKey and clears pendingRestores on success.
		mocks.enqueueAgentStart.mockResolvedValueOnce({
			kind: "queued",
			item: { ...summary, queueId: "queue-restored", position: 1 },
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
		const retried = await retryPendingQueueRestore(saved.id);
		expect(retried).toBe(true);
		expect(mocks.enqueueAgentStart).toHaveBeenCalledTimes(2);
		expect(mocks.enqueueAgentStart.mock.calls[1][1].idempotencyKey).toBe(
			firstKey,
		);
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(0);

		// Explicit discard removes an unconfirmed restore.
		useWorkStartQueueStore.getState().upsertPendingRestore(saved);
		discardPendingQueueRestore(saved.id);
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(0);
	});

	it("removes old item BEFORE enqueuing replacement so it cannot run twice, and preserves task with same key if enqueue fails", async () => {
		const detail: QueuedStartDetail = {
			...summary,
			note: "Run smoke suite",
			restore,
		};

		// If the old entry already started or is currently starting, do NOT enqueue a replacement.
		for (const code of [
			"agent_start_queue_not_found",
			"agent_start_queue_starting",
		]) {
			vi.clearAllMocks();
			mocks.removeQueuedAgentStart.mockRejectedValueOnce(
				new DureBackendRequestError(code, "already claimed", {
					kind: "operation",
					disposition: "terminal",
				}),
			);
			const skipped = await replaceQueuedWorkItemField("local", detail, {
				kind: "model",
				model: "opus",
			});
			expect(skipped).toBeNull();
			expect(mocks.enqueueAgentStart).not.toHaveBeenCalled();
			expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(0);
		}

		// If remove succeeds and enqueue fails (e.g. lost answer), keep the task in pendingRestores
		// and reuse the exact same idempotencyKey on Try again.
		vi.clearAllMocks();
		mocks.removeQueuedAgentStart.mockResolvedValueOnce({
			queueId: "queue-1",
			removed: summary,
			restore,
			routeAuthority: route,
		});
		mocks.enqueueAgentStart.mockRejectedValueOnce(new Error("answer lost"));

		const failed = await replaceQueuedWorkItemField("local", detail, {
			kind: "model",
			model: "opus",
		});
		expect(failed).toBeNull();
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(1);
		const pending = useWorkStartQueueStore.getState().pendingRestores[0];
		const replaceKey = mocks.enqueueAgentStart.mock.calls[0][1].idempotencyKey;
		expect(pending.id).toBe(replaceKey);
		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			"answer lost",
			expect.objectContaining({
				action: expect.objectContaining({ label: t("common.retry") }),
			}),
		);

		mocks.enqueueAgentStart.mockResolvedValueOnce({
			kind: "queued",
			item: { ...summary, queueId: "queue-2", position: 1, model: "opus" },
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
		const retried = await retryPendingQueueRestore(pending.id);
		expect(retried).toBe(true);
		expect(mocks.enqueueAgentStart.mock.calls[1][1].idempotencyKey).toBe(
			replaceKey,
		);
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(0);

		// Normal path: remove runs first, then enqueue, then new key is selected.
		vi.clearAllMocks();
		const callOrder: string[] = [];
		mocks.removeQueuedAgentStart.mockImplementationOnce(async () => {
			callOrder.push("remove");
			return {
				queueId: "queue-1",
				removed: summary,
				restore,
				routeAuthority: route,
			};
		});
		mocks.enqueueAgentStart.mockImplementationOnce(async () => {
			callOrder.push("enqueue");
			return {
				kind: "queued",
				item: { ...summary, queueId: "queue-3", position: 1 },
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
		mocks.listQueuedAgentStarts.mockResolvedValueOnce({
			items: [{ ...summary, queueId: "queue-3", position: 1, model: "opus" }],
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
		expect(replacedId).toBe("queue-3");
		expect(callOrder).toEqual(["remove", "enqueue"]);
		expect(useWorkStartQueueStore.getState().selectedKey).toBe(
			queueItemKey("local", "queue-3"),
		);
		expect(
			useWorkStartQueueStore.getState().byProfile.local?.items[0]?.queueId,
		).toBe("queue-3");
		expect(mocks.showToast).toHaveBeenCalledWith(
			t("work.queue.toast.modelChanged", { title: detail.title }),
		);
	});

	it("re-reads queue after a lost removal answer: does nothing if still there, keeps task in pendingRestores without auto-enqueueing if gone or unreadable", async () => {
		const detail: QueuedStartDetail = {
			...summary,
			note: "Run smoke suite",
			restore,
		};

		// Case 1: removal answer lost, re-read shows the item is STILL in the queue -> nothing changed.
		mocks.removeQueuedAgentStart.mockRejectedValueOnce(new Error("socket dropped"));
		mocks.listQueuedAgentStarts.mockResolvedValueOnce({
			items: [summary],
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
		await expect(
			replaceQueuedWorkItemField("local", detail, { kind: "model", model: "opus" }),
		).resolves.toBeNull();
		expect(mocks.enqueueAgentStart).not.toHaveBeenCalled();
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(0);
		expect(mocks.showErrorToast).toHaveBeenCalledWith("socket dropped");

		// Case 2: removal answer lost, re-read shows the item is GONE -> keep in pendingRestores,
		// do NOT auto-enqueue, tell the person it may already have started.
		vi.clearAllMocks();
		mocks.removeQueuedAgentStart.mockRejectedValueOnce(new Error("socket dropped"));
		mocks.listQueuedAgentStarts.mockResolvedValueOnce({
			items: [],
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
		await expect(
			replaceQueuedWorkItemField("local", detail, { kind: "model", model: "opus" }),
		).resolves.toBeNull();
		expect(mocks.enqueueAgentStart).not.toHaveBeenCalled();
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(1);
		const savedGone = useWorkStartQueueStore.getState().pendingRestores[0];
		expect(savedGone.restore.start.note).toBe("Run smoke suite");
		expect(savedGone.patch).toEqual({ kind: "model", model: "opus" });
		expect(savedGone.error).toBe(t("work.queue.removeAnswerLost"));
		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			t("work.queue.removeAnswerLost"),
			expect.objectContaining({
				action: expect.objectContaining({ label: t("common.retry") }),
			}),
		);

		// Case 3: removal answer lost AND re-read fails -> also keep in pendingRestores without auto-enqueueing.
		useWorkStartQueueStore.getState().reset();
		vi.clearAllMocks();
		mocks.removeQueuedAgentStart.mockRejectedValueOnce(new Error("socket dropped"));
		mocks.listQueuedAgentStarts.mockRejectedValueOnce(new Error("offline"));
		await expect(
			replaceQueuedWorkItemField("local", detail, { kind: "model", model: "opus" }),
		).resolves.toBeNull();
		expect(mocks.enqueueAgentStart).not.toHaveBeenCalled();
		expect(useWorkStartQueueStore.getState().pendingRestores).toHaveLength(1);
		expect(useWorkStartQueueStore.getState().pendingRestores[0].error).toBe(
			t("work.queue.removeAnswerLost"),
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
