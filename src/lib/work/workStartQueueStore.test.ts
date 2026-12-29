import { afterEach, describe, expect, it } from "vitest";
import type { QueuedStartSummary } from "@/lib/ipc/dureAgentStartQueue";
import { queueItemKey } from "./workStartQueue";
import {
	allQueuedWorkEntries,
	isQueueSupportedOnProfile,
	selectedQueuedWorkEntry,
	useWorkStartQueueStore,
} from "./workStartQueueStore";

const makeItem = (queueId: string, position: number): QueuedStartSummary => ({
	queueId,
	idempotencyKey: `key-${queueId}`,
	position,
	title: `Task ${queueId}`,
	projectName: null,
	providerId: "claude",
	accountName: null,
	model: null,
	effort: null,
	permissionMode: null,
	notePreview: "Note",
	createdAtMs: 1_000,
	updatedAtMs: 1_000,
	waitReason: null,
	canStartNow: true,
	unreadable: false,
});

afterEach(() => {
	useWorkStartQueueStore.getState().reset();
});

describe("workStartQueueStore", () => {
	it("orders local items ahead of remote backends and ignores unsupported profiles", () => {
		const store = useWorkStartQueueStore.getState();
		store.setProfileSnapshot("ssh-b", {
			supported: true,
			items: [makeItem("q-b1", 1)],
			room: null,
		});
		store.setProfileSnapshot("ssh-a", {
			supported: false,
			items: [makeItem("q-old", 1)],
			room: null,
		});
		store.setProfileSnapshot("local", {
			supported: true,
			items: [makeItem("q-l1", 1), makeItem("q-l2", 2)],
			room: null,
		});

		const { byProfile } = useWorkStartQueueStore.getState();
		expect(
			allQueuedWorkEntries(byProfile).map((entry) => entry.item.queueId),
		).toEqual(["q-l1", "q-l2", "q-b1"]);
		expect(isQueueSupportedOnProfile(byProfile, "local")).toBe(true);
		expect(isQueueSupportedOnProfile(byProfile, "ssh-a")).toBe(false);
		expect(isQueueSupportedOnProfile(byProfile, "unknown")).toBe(false);
	});

	it("clears selectedKey automatically when the selected item leaves the queue", () => {
		const store = useWorkStartQueueStore.getState();
		store.setProfileSnapshot("local", {
			supported: true,
			items: [makeItem("q-1", 1), makeItem("q-2", 2)],
			room: null,
		});
		const key = queueItemKey("local", "q-1");
		store.select(key);
		expect(selectedQueuedWorkEntry(useWorkStartQueueStore.getState())?.key).toBe(
			key,
		);

		// q-1 launched on its own and disappeared from the next snapshot.
		store.setProfileSnapshot("local", {
			supported: true,
			items: [makeItem("q-2", 1)],
			room: null,
		});
		expect(useWorkStartQueueStore.getState().selectedKey).toBeNull();
		expect(
			selectedQueuedWorkEntry(useWorkStartQueueStore.getState()),
		).toBeNull();
	});
});
