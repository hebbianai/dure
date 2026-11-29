import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MessageImageSourceV1 } from "./agentConversationTypes";

const ipc = vi.hoisted(() => ({
	readProviderTranscriptImages: vi.fn(),
	readChatAttachment: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ipc);

/** The module afresh, with nothing kept from another test. */
async function reads() {
	vi.resetModules();
	return import("./messageImageReads");
}

const image = (data: string) => ({ mime: "image/png", dataB64: data });

function pasted(
	record: number,
	index = 0,
): Extract<MessageImageSourceV1, { kind: "provider_transcript" }> {
	return {
		kind: "provider_transcript",
		provider: "claude",
		conversationId: "c1",
		record,
		index,
	};
}

/** A read that settles when the test says. */
function deferred() {
	let settle!: (images: unknown) => void;
	let fail!: (error: Error) => void;
	const promise = new Promise((resolve, reject) => {
		settle = resolve;
		fail = reject;
	});
	return { promise, settle, fail };
}

describe("readMessageImage", () => {
	beforeEach(() => {
		ipc.readProviderTranscriptImages.mockReset();
		ipc.readChatAttachment.mockReset();
	});
	afterEach(() => vi.restoreAllMocks());

	it("reads a message's record once for all of its thumbnails", async () => {
		const { readMessageImage } = await reads();
		ipc.readProviderTranscriptImages.mockResolvedValue(
			Array.from({ length: 20 }, (_, index) =>
				index === 7 ? null : image(`i${index}`),
			),
		);
		const thumbnails = Array.from({ length: 20 }, (_, index) =>
			readMessageImage(pasted(40, index)).then(
				({ dataB64 }) => dataB64,
				() => "unavailable",
			),
		);
		const shown = await Promise.all(thumbnails);
		expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(1);
		expect(ipc.readProviderTranscriptImages).toHaveBeenCalledWith(
			"claude",
			"c1",
			40,
		);
		expect(shown[0]).toBe("i0");
		expect(shown[7]).toBe("unavailable");
		// A row shown again reads nothing again.
		await readMessageImage(pasted(40, 3));
		expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(1);
	});

	it("reads at most two records at once, the rest in turn", async () => {
		const { readMessageImage } = await reads();
		const pending = [deferred(), deferred(), deferred()];
		for (const { promise } of pending) {
			ipc.readProviderTranscriptImages.mockReturnValueOnce(promise);
		}
		const shown = [1, 2, 3].map((record) => readMessageImage(pasted(record)));
		await vi.waitFor(() =>
			expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(2),
		);
		pending[0]?.settle([image("one")]);
		await expect(shown[0]).resolves.toEqual(image("one"));
		await vi.waitFor(() =>
			expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(3),
		);
		pending[1]?.settle([image("two")]);
		pending[2]?.settle([image("three")]);
		await expect(Promise.all(shown.slice(1))).resolves.toEqual([
			image("two"),
			image("three"),
		]);
	});

	it("keeps no failed read, and only the most recent records", async () => {
		const { readMessageImage } = await reads();
		ipc.readProviderTranscriptImages.mockRejectedValueOnce(new Error("gone"));
		await expect(readMessageImage(pasted(1))).rejects.toThrow("gone");
		ipc.readProviderTranscriptImages.mockResolvedValue([image("back")]);
		await expect(readMessageImage(pasted(1))).resolves.toEqual(image("back"));
		expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(2);
		for (let record = 2; record <= 9; record += 1) {
			await readMessageImage(pasted(record));
		}
		// Record 1 is the least recently asked of nine: it was let go.
		await readMessageImage(pasted(1));
		expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(11);
		await readMessageImage(pasted(9));
		expect(ipc.readProviderTranscriptImages).toHaveBeenCalledTimes(11);
	});

	it("reads a composer's file through its own read", async () => {
		const { readMessageImage } = await reads();
		ipc.readChatAttachment.mockResolvedValue(image("file"));
		await expect(
			readMessageImage({ kind: "chat_attachment", path: "/a/1.png" }),
		).resolves.toEqual(image("file"));
		expect(ipc.readChatAttachment).toHaveBeenCalledWith("/a/1.png");
	});
});
