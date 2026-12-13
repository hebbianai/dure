import { describe, expect, it, vi } from "vitest";
import { InboxWakeReads } from "@/lib/interactions/inboxWakeReads";
import type { InboxWakeReceiptV1 } from "@/lib/ipc/inboxWakeReceipt";

const receipt = (total: number): InboxWakeReceiptV1 => ({
	messages: Array.from({ length: total }, (_, index) => ({
		interactionId: `message.${index}`,
		kind: "message",
		title: `Note ${index}`,
		text: `Note ${index}`,
		recordedAtMs: index,
	})),
	total,
});

describe("inbox wake reads", () => {
	it("reads a wake once for every row that shows it, per backend", async () => {
		const readWake = vi.fn(async () => receipt(1));
		const reads = new InboxWakeReads(readWake);
		const wake = { reference: "aaaaaaaaaaaa", messages: 1 };
		expect(reads.known("local", wake)).toBeUndefined();
		await Promise.all([reads.read("local", wake), reads.read("local", wake)]);
		await reads.read("local", wake);
		expect(readWake).toHaveBeenCalledTimes(1);
		expect(reads.known("local", wake)).toEqual(receipt(1));
		await reads.read("remote", wake);
		expect(readWake).toHaveBeenCalledTimes(2);
	});

	it("asks again about a refusal or an incomplete digest only after a while", async () => {
		let now = 0;
		const answers: Array<() => Promise<InboxWakeReceiptV1>> = [
			async () => {
				throw new Error("orchestration_method_unsupported");
			},
			async () => receipt(1),
			async () => receipt(4),
		];
		const readWake = vi.fn(() =>
			(answers.shift() as () => Promise<InboxWakeReceiptV1>)(),
		);
		const reads = new InboxWakeReads(readWake, () => now);
		const digest = { reference: "aaaaaaaaaaaa", messages: 5 };
		await expect(reads.read("local", digest)).resolves.toBeUndefined();
		await reads.read("local", digest);
		expect(readWake).toHaveBeenCalledTimes(1);
		now += 60_000;
		await expect(reads.read("local", digest)).resolves.toEqual(receipt(1));
		await reads.read("local", digest);
		expect(reads.known("local", digest)).toEqual(receipt(1));
		expect(readWake).toHaveBeenCalledTimes(2);
		now += 60_000;
		await reads.read("local", digest);
		now += 3_600_000;
		await reads.read("local", digest);
		expect(readWake).toHaveBeenCalledTimes(3);
		expect(reads.known("local", digest)?.total).toBe(4);
	});

	it("names the last wake of every agent in a list without flooding the backend", async () => {
		// As the control plane admits requests: at most 16, and no queue.
		let active = 0;
		const readWake = vi.fn(async () => {
			if (active >= 16) throw new Error("backend_busy");
			active += 1;
			await new Promise((resolve) => setTimeout(resolve, 0));
			active -= 1;
			return receipt(1);
		});
		const reads = new InboxWakeReads(readWake);
		const answers = await Promise.all(
			Array.from({ length: 100 }, (_, index) =>
				reads.read("local", { reference: `wake-${index}`, messages: 1 }),
			),
		);
		expect(answers.filter((answer) => answer?.total === 1)).toHaveLength(100);
		expect(readWake).toHaveBeenCalledTimes(100);
	});
});
