import { describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	enqueueAgentStart,
	getQueuedAgentStart,
	listQueuedAgentStarts,
	readWorkingAgentsLimit,
	removeQueuedAgentStart,
	reorderQueuedAgentStart,
	setWorkingAgentsLimit,
	startQueuedAgentNow,
} from "./dureAgentStartQueue";

const authority = testDureBackendRouteAuthority("local", "gen-1", "local");

function envelope(result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: "local",
		backendGeneration: "gen-1",
		routeAuthority: authority,
		result: { schemaVersion: 1, ...result },
	};
}

const sampleRoom = {
	workingAgents: 4,
	maxWorking: 4,
	configuredMaxWorking: null,
	autoMaxWorking: 4,
	loadLevel: "normal",
	memoryLevel: "normal",
};

const sampleSummary = {
	queueId: "queue-111111111111",
	idempotencyKey: "key-1",
	position: 1,
	title: "Check auth tests",
	projectName: "dure",
	providerId: "claude",
	accountName: "Work",
	model: "sonnet",
	effort: "high",
	permissionMode: "require_approvals",
	notePreview: "Run the auth suite and summarize failures.",
	createdAtMs: 1_700_000_000_000,
	updatedAtMs: 1_700_000_001_000,
	waitReason: {
		kind: "computer_busy",
		workingAgents: 4,
		maxWorking: 4,
	},
	canStartNow: true,
};

const sampleRestore = {
	start: {
		schemaVersion: 1,
		idempotencyKey: "key-1",
		note: "Run the auth suite and summarize failures.",
		place: { kind: "no_project" },
		providerId: "claude",
	},
	permissionInherited: true,
	source: "desktop_or_cli",
	notify: null,
	noRecovery: false,
	ephemeral: false,
};

describe("dureAgentStartQueue IPC", () => {
	it("lists queued starts and parses room and unknown future wait reasons safely", async () => {
		const invoke = vi.fn().mockResolvedValue(
			envelope({
				items: [
					sampleSummary,
					{
						...sampleSummary,
						queueId: "queue-222222222222",
						position: 2,
						waitReason: { kind: "some_future_reason", extra: true },
						canStartNow: false,
					},
				],
				room: sampleRoom,
			}),
		);

		const snapshot = await listQueuedAgentStarts("local", invoke);
		expect(snapshot?.room).toEqual(sampleRoom);
		expect(snapshot?.items).toHaveLength(2);
		expect(snapshot?.items[0].waitReason).toEqual({
			kind: "computer_busy",
			workingAgents: 4,
			maxWorking: 4,
			loadCritical: false,
			memoryCritical: false,
		});
		expect(snapshot?.items[1].waitReason).toEqual({ kind: "unknown" });
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.queue.list",
				body: { schemaVersion: 1 },
			}),
		);
	});

	it("returns undefined cleanly when the backend predates agent_spawn.queue.v1", async () => {
		const invoke = vi.fn().mockRejectedValue({
			code: "backend_transport_profile_capability_missing",
			message: "missing capability",
			details: { capability: "agent_spawn.queue.v1" },
		});
		await expect(listQueuedAgentStarts("local", invoke)).resolves.toBeUndefined();
		await expect(
			getQueuedAgentStart("local", "queue-111111111111", authority, invoke),
		).resolves.toBeUndefined();
		await expect(readWorkingAgentsLimit("local", invoke)).resolves.toBeUndefined();
	});

	it("reads detail with full note and restore payload", async () => {
		const invoke = vi.fn().mockResolvedValue(
			envelope({
				item: {
					...sampleSummary,
					note: "Full detailed prompt text",
					restore: sampleRestore,
				},
				room: sampleRoom,
			}),
		);
		const detail = await getQueuedAgentStart(
			"local",
			"queue-111111111111",
			authority,
			invoke,
		);
		expect(detail?.item.note).toBe("Full detailed prompt text");
		expect(detail?.item.restore).toEqual(sampleRestore);
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.queue.get",
				body: { schemaVersion: 1, queueId: "queue-111111111111" },
			}),
		);
	});

	it.each([{}, { issue: "8" }])(
		"round-trips the optional issue on remove and enqueue with %j",
		async (fields) => {
			const restore = { ...sampleRestore, ...fields };
			const invoke = vi
				.fn()
				.mockResolvedValueOnce(
					envelope({
						queueId: sampleSummary.queueId,
						removed: sampleSummary,
						restore,
					}),
				)
				.mockResolvedValueOnce(
					envelope({ item: sampleSummary, room: sampleRoom }),
				);
			const removed = await removeQueuedAgentStart(
				"local",
				sampleSummary.queueId,
				authority,
				invoke,
			);
			expect(removed.restore).toStrictEqual(restore);
			if (!removed.restore) throw new Error("Expected a restore payload");
			const start = { ...removed.restore.start, idempotencyKey: "undo" };
			await enqueueAgentStart(
				"local",
				{ ...removed.restore, idempotencyKey: "undo", start },
				authority,
				invoke,
			);
			expect(invoke.mock.calls[1][1].body).toStrictEqual({
				schemaVersion: 1,
				idempotencyKey: "undo",
				start,
				permissionInherited: true,
				source: "desktop_or_cli",
				...fields,
			});
		},
	);

	it("enqueues, starts now, reorders, removes with restore, and configures working limit", async () => {
		const invoke = vi
			.fn()
			.mockResolvedValueOnce(
				envelope({ item: sampleSummary, room: sampleRoom }),
			)
			.mockResolvedValueOnce(
				envelope({
					queueId: sampleSummary.queueId,
					started: { schemaVersion: 1 },
				}),
			)
			.mockResolvedValueOnce(
				envelope({
					queueId: sampleSummary.queueId,
					position: 1,
					items: [sampleSummary],
				}),
			)
			.mockResolvedValueOnce(
				envelope({
					queueId: sampleSummary.queueId,
					removed: sampleSummary,
					restore: sampleRestore,
				}),
			)
			.mockResolvedValueOnce(
				envelope({
					room: { ...sampleRoom, maxWorking: 6, configuredMaxWorking: 6 },
				}),
			);

		const enqueued = await enqueueAgentStart(
			"local",
			{
				idempotencyKey: "key-1",
				start: sampleRestore.start,
			},
			authority,
			invoke,
		);
		expect(enqueued.kind).toBe("queued");
		expect(invoke.mock.calls[0]?.[1]).toEqual(
			expect.objectContaining({
				operation: "agent_spawn.queue.enqueue",
				body: expect.not.objectContaining({ permissionInherited: true }),
			}),
		);

		const started = await startQueuedAgentNow(
			"local",
			sampleSummary.queueId,
			authority,
			invoke,
		);
		expect(started.queueId).toBe(sampleSummary.queueId);
		expect(started.alreadyStarted).toBe(false);

		const reordered = await reorderQueuedAgentStart(
			"local",
			sampleSummary.queueId,
			"first",
			authority,
			invoke,
		);
		expect(reordered.position).toBe(1);

		const removed = await removeQueuedAgentStart(
			"local",
			sampleSummary.queueId,
			authority,
			invoke,
		);
		expect(removed.restore).toEqual(sampleRestore);

		const updatedLimit = await setWorkingAgentsLimit(
			"local",
			99,
			authority,
			invoke,
		);
		expect(updatedLimit.room.configuredMaxWorking).toBe(6);
		expect(invoke).toHaveBeenLastCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.queue.limit.set",
				body: { schemaVersion: 1, maxWorking: 32 },
			}),
		);
	});

	it("rejects malformed responses as contract errors", async () => {
		const invoke = vi.fn().mockResolvedValue(envelope({ room: { maxWorking: 0 } }));
		await expect(readWorkingAgentsLimit("local", invoke)).rejects.toMatchObject({
			code: "agent_start_queue_response_invalid",
		});
	});

	it("forwards permissionInherited only when requested", async () => {
		const invoke = vi
			.fn()
			.mockResolvedValue(envelope({ item: sampleSummary, room: sampleRoom }));
		await enqueueAgentStart(
			"local",
			{
				idempotencyKey: "key-inherit",
				start: sampleRestore.start,
				permissionInherited: true,
			},
			authority,
			invoke,
		);
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_spawn.queue.enqueue",
				body: expect.objectContaining({ permissionInherited: true }),
			}),
		);
	});
});
