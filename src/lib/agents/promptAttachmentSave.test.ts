import { describe, expect, it, vi } from "vitest";
import { createPromptAttachmentSave } from "./promptAttachmentSave";

const image = { fileName: "image.png", dataB64: "QUJD" };

describe("prompt attachment persistence", () => {
	it("shares a pending save and reuses its paths for unchanged files", async () => {
		const draft = createPromptAttachmentSave();
		let finish!: (paths: string[]) => void;
		const persist = vi.fn(
			() =>
				new Promise<string[]>((resolve) => {
					finish = resolve;
				}),
		);
		const first = draft.save("local", [image], persist);
		const retry = draft.save("local", [{ ...image }], persist);
		expect(retry).toBe(first);
		await Promise.resolve();
		finish(["/saved/image.png"]);
		await expect(retry).resolves.toEqual(["/saved/image.png"]);
		await expect(draft.save("local", [image], persist)).resolves.toEqual([
			"/saved/image.png",
		]);
		expect(persist).toHaveBeenCalledTimes(1);
	});

	it.each([
		{ scope: "other-host", files: [image] },
		{ scope: "local", files: [{ ...image, fileName: "renamed.png" }] },
		{ scope: "local", files: [{ ...image, dataB64: "REVG" }] },
		{ scope: "local", files: [image, { ...image, fileName: "second.png" }] },
	])(
		"saves again when files or their destination change: %j",
		async ({ scope, files }) => {
			const draft = createPromptAttachmentSave();
			const persist = vi
				.fn()
				.mockResolvedValueOnce(["/first/image.png"])
				.mockResolvedValueOnce(["/next/image.png"]);
			await draft.save("local", [image], persist);
			await expect(draft.save(scope, files, persist)).resolves.toEqual([
				"/next/image.png",
			]);
			expect(persist).toHaveBeenCalledTimes(2);
		},
	);

	it("preserves attachment order and snapshots mutable caller input", async () => {
		const draft = createPromptAttachmentSave();
		const files = [{ ...image }, { ...image, fileName: "second.png" }];
		const persist = vi.fn(async (saved) =>
			saved.map((file: typeof image) => `/saved/${file.fileName}`),
		);
		const first = draft.save("local", files, persist);
		files[0].fileName = "renamed.png";
		await expect(first).resolves.toEqual([
			"/saved/image.png",
			"/saved/second.png",
		]);
		await draft.save("local", files, persist);
		await expect(
			draft.save("local", [...files].reverse(), persist),
		).resolves.toEqual(["/saved/second.png", "/saved/renamed.png"]);
		expect(persist).toHaveBeenCalledTimes(3);
	});

	it("retries a failed save instead of retaining its rejection", async () => {
		const draft = createPromptAttachmentSave();
		const persist = vi
			.fn()
			.mockRejectedValueOnce(new Error("disk full"))
			.mockResolvedValueOnce(["/saved/image.png"]);
		await expect(draft.save("local", [image], persist)).rejects.toThrow(
			"disk full",
		);
		await expect(draft.save("local", [image], persist)).resolves.toEqual([
			"/saved/image.png",
		]);
	});

	it("forgets completed composition, including an empty attachment draft", async () => {
		const draft = createPromptAttachmentSave();
		const persist = vi.fn().mockResolvedValue(["/saved/image.png"]);
		await draft.save("local", [image], persist);
		draft.clear();
		await draft.save("local", [image], persist);
		await expect(draft.save("local", [], persist)).resolves.toEqual([]);
		await draft.save("local", [image], persist);
		expect(persist).toHaveBeenCalledTimes(3);
	});

	it("does not let a retired save's failure discard its successor", async () => {
		const draft = createPromptAttachmentSave();
		let fail!: (cause: Error) => void;
		const old = draft.save(
			"local",
			[image],
			() =>
				new Promise((_, reject) => {
					fail = reject;
				}),
		);
		const failure = expect(old).rejects.toThrow("old save failed");
		draft.clear();
		const persist = vi.fn().mockResolvedValue(["/saved/new.png"]);
		await draft.save("local", [image], persist);
		fail(new Error("old save failed"));
		await failure;
		await expect(draft.save("local", [image], persist)).resolves.toEqual([
			"/saved/new.png",
		]);
		expect(persist).toHaveBeenCalledTimes(1);
	});
});
