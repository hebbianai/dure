import { describe, expect, it, vi } from "vitest";
import {
	createUnfinishedChoices,
	type DismissUnfinishedAnswer,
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

	it("records failure states and allows retrying dismissal and Go on", async () => {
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

		// Go on records failure and reuses the same actionId across retries until it succeeds.
		const seenIds: string[] = [];
		await choices.runGoOn("k1", async (actionId) => {
			seenIds.push(actionId);
			return "Resume failed";
		});
		expect(choices.goOnState("k1")).toEqual({ failed: "Resume failed" });

		await choices.runGoOn("k1", async (actionId) => {
			seenIds.push(actionId);
			return undefined;
		});
		expect(seenIds).toHaveLength(2);
		expect(seenIds[0]).toBeTruthy();
		expect(seenIds[1]).toBe(seenIds[0]);
		expect(choices.goOnState("k1")).toBe("sent");
		expect(readAgain).toHaveBeenCalledTimes(3);
	});
});
