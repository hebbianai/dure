import { describe, expect, it, vi } from "vitest";
import {
	createUnfinishedChoices,
	type DismissUnfinishedAnswer,
	type GoOnIds,
} from "./unfinishedChoices";

function setup(
	dismiss: (
		hubId: string,
		agentId: string,
		episode: string,
	) => Promise<DismissUnfinishedAnswer>,
) {
	const port = {
		changed: vi.fn(),
		readAgain: vi.fn(),
		dismiss: vi.fn(dismiss),
	};
	return { ...port, choices: createUnfinishedChoices(port) };
}

describe("unfinishedChoices (#4859)", () => {
	it("marks dismissed on success, deduplicates presses, and refreshes hubs", async () => {
		let resolve!: (answer: DismissUnfinishedAnswer) => void;
		const { choices, dismiss, changed, readAgain } = setup(
			() => new Promise((r) => { resolve = r; }),
		);

		const first = choices.dismiss("hub-1", "agent-1", "ep-1");
		expect(choices.dismissState("hub-1", "agent-1", "ep-1")).toBe("sending");
		expect(choices.isDismissed("hub-1", "agent-1", "ep-1")).toBe(false);

		// Second press while sending is ignored.
		await choices.dismiss("hub-1", "agent-1", "ep-1");
		expect(dismiss).toHaveBeenCalledTimes(1);

		resolve({ outcome: "dismissed" });
		await first;
		expect(choices.isDismissed("hub-1", "agent-1", "ep-1")).toBe(true);
		expect(readAgain).toHaveBeenCalledTimes(1);
		expect(changed).toHaveBeenCalledTimes(2);

		// Repeat press after dismissed does not re-send.
		await choices.dismiss("hub-1", "agent-1", "ep-1");
		expect(dismiss).toHaveBeenCalledTimes(1);
	});

	it("keeps IDs on lost/unsure failures and mints fresh IDs after definite resume or post failures", async () => {
		const { choices, dismiss, readAgain } = setup(async () => {
			throw new Error("offline");
		});
		await choices.dismiss("hub-1", "agent-1", "ep-1");
		expect(choices.dismissState("hub-1", "agent-1", "ep-1")).toBe("not_reached");
		expect(choices.isDismissed("hub-1", "agent-1", "ep-1")).toBe(false);
		expect(readAgain).toHaveBeenCalledTimes(1);

		// Retryable after failure.
		dismiss.mockResolvedValueOnce({ outcome: "dismissed" });
		await choices.dismiss("hub-1", "agent-1", "ep-1");
		expect(choices.isDismissed("hub-1", "agent-1", "ep-1")).toBe(true);

		const seen: GoOnIds[] = [];
		// Lost answer (no clear flags): keeps both resumeId and postId.
		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return { failed: "Lost answer" };
		});
		expect(choices.goOnState("k1")).toEqual({ failed: "Lost answer" });

		// Definite resume failure (`clearResumeId: true`): previous IDs were reused here,
		// and the next attempt mints a fresh resumeId while preserving postId.
		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return { failed: "Resume failed", clearResumeId: true };
		});
		expect(seen[1]).toEqual(seen[0]);

		// Definite post failure after resume succeeded (`clearPostId: "if_not_unsure"`):
		// resumeId is new, postId is still the same, and the next attempt keeps the
		// succeeded resumeId while minting a fresh postId.
		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return { failed: "Post refused", clearPostId: "if_not_unsure" };
		});
		expect(seen[2]!.resumeId).not.toBe(seen[1]!.resumeId);
		expect(seen[2]!.postId).toBe(seen[1]!.postId);

		// Once a post attempt is marked `postUnsure`, a subsequent offline or pre-write
		// refusal (`"if_not_unsure"`) MUST keep the same postId to avoid duplicate posts,
		// while a `"definite"` backend rejection still mints a fresh postId.
		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return { failed: "Lost post answer", clearPostId: false, postUnsure: true };
		});
		expect(seen[3]!.resumeId).toBe(seen[2]!.resumeId);
		expect(seen[3]!.postId).not.toBe(seen[2]!.postId);

		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return { failed: "Offline retry", clearPostId: "if_not_unsure" };
		});
		expect(seen[4]!.postId).toBe(seen[3]!.postId);

		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return { failed: "Rejected by provider", clearPostId: "definite" };
		});
		expect(seen[5]!.postId).toBe(seen[3]!.postId);

		// Final retry succeeds: resumeId stayed identical (already resumed), postId is fresh.
		await choices.runGoOn("k1", async (ids) => {
			seen.push(ids);
			return undefined;
		});
		expect(seen[6]!.resumeId).toBe(seen[2]!.resumeId);
		expect(seen[6]!.postId).not.toBe(seen[5]!.postId);
		expect(choices.goOnState("k1")).toBe("sent");
		expect(readAgain).toHaveBeenCalledTimes(3);
	});
});
