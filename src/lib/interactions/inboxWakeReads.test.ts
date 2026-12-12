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

	it("tries again after a failed read", async () => {
		const readWake = vi
			.fn<() => Promise<InboxWakeReceiptV1>>()
			.mockRejectedValueOnce(new Error("orchestration_method_unsupported"))
			.mockResolvedValue(receipt(1));
		const reads = new InboxWakeReads(readWake);
		const wake = { reference: "aaaaaaaaaaaa", messages: 1 };
		await expect(reads.read("local", wake)).rejects.toThrow();
		await expect(reads.read("local", wake)).resolves.toEqual(receipt(1));
	});

	it("keeps no answer the backend may still add to", async () => {
		const answers = [receipt(0), receipt(1), receipt(4)];
		const readWake = vi.fn(async () => answers.shift() as InboxWakeReceiptV1);
		const reads = new InboxWakeReads(readWake);
		const digest = { reference: "aaaaaaaaaaaa", messages: 5 };
		await reads.read("local", digest);
		await reads.read("local", digest);
		expect(reads.known("local", digest)).toBeUndefined();
		await reads.read("local", digest);
		await reads.read("local", digest);
		expect(readWake).toHaveBeenCalledTimes(3);
		expect(reads.known("local", digest)?.total).toBe(4);
	});
});
