// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	createDraftAttachmentPictureStore,
	createSmallPictureCache,
	draftAttachmentPicturePlan,
	pictureMediaType,
	smallPicture,
} from "@/lib/files/draftAttachmentPictures";

function stubImageAndCanvas(
	resolveSize: (src: string) => [number, number] | Error = () => [1200, 800],
) {
	const decoded: string[] = [];
	vi.stubGlobal(
		"Image",
		class {
			src = "";
			naturalWidth = 0;
			naturalHeight = 0;
			async decode() {
				const outcome = resolveSize(this.src);
				if (outcome instanceof Error) throw outcome;
				decoded.push(this.src);
				[this.naturalWidth, this.naturalHeight] = outcome;
			}
		},
	);
	const drawImage = vi.fn();
	vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
		drawImage,
	} as never);
	vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(
		function (this: HTMLCanvasElement) {
			return `data:image/png;base64,thumb-${this.width}x${this.height}`;
		},
	);
	return { decoded, drawImage };
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

describe("draft attachment thumbnails", () => {
	it("resolves drawable image media types from explicit MIME type or file name extension", () => {
		expect(
			pictureMediaType({ fileName: "shot.png", mediaType: "image/png" }),
		).toBe("image/png");
		expect(
			pictureMediaType({
				fileName: "clipboard",
				mediaType: "IMAGE/JPEG; charset=binary",
			}),
		).toBe("image/jpeg");
		expect(pictureMediaType({ fileName: "photo.JPG" })).toBe("image/jpeg");
		expect(pictureMediaType({ fileName: "anim.gif", mediaType: "" })).toBe(
			"image/gif",
		);
		expect(
			pictureMediaType({
				fileName: "preview.webp",
				mediaType: "application/octet-stream",
			}),
		).toBe("image/webp");

		// Non-images and SVG stay filename chips.
		for (const file of [
			{ fileName: "notes.pdf", mediaType: "application/pdf" },
			{ fileName: "notes.txt" },
			{ fileName: "main.rs" },
			{ fileName: "icon.svg", mediaType: "image/svg+xml" },
			{ fileName: "icon.svg" },
			{ fileName: "fake.png", mediaType: "text/plain" },
			{ fileName: "README" },
		]) {
			expect(pictureMediaType(file)).toBeUndefined();
		}
	});

	it("draws supported images down to at most 256px without upscaling or throwing", async () => {
		const sizes = new Map<string, [number, number] | Error>([
			["data:image/png;base64,LARGE", [1200, 800]],
			["data:image/jpeg;base64,SMALL", [90, 120]],
			["data:image/webp;base64,EMPTY", [0, 0]],
			["data:image/png;base64,CORRUPT", new Error("bad image")],
		]);
		const { decoded, drawImage } = stubImageAndCanvas(
			(src) => sizes.get(src) ?? [100, 100],
		);

		await expect(smallPicture("LARGE", "image/png")).resolves.toBe(
			"data:image/png;base64,thumb-256x171",
		);
		await expect(smallPicture("SMALL", "IMAGE/JPEG")).resolves.toBe(
			"data:image/png;base64,thumb-90x120",
		);
		await expect(smallPicture("EMPTY", "image/webp")).resolves.toBeUndefined();
		await expect(smallPicture("CORRUPT", "image/png")).resolves.toBeUndefined();
		await expect(smallPicture("", "image/png")).resolves.toBeUndefined();
		await expect(
			smallPicture("LARGE", "application/pdf"),
		).resolves.toBeUndefined();

		// Canvas export errors fall back to undefined without throwing.
		vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(
			() => {
				throw new Error("canvas failed");
			},
		);
		await expect(smallPicture("LARGE", "image/png")).resolves.toBeUndefined();
		expect(decoded).toHaveLength(4);
		expect(drawImage).toHaveBeenCalledTimes(3);
	});

	it("bounds small picture cache entries with LRU eviction and supports silent clear", () => {
		const cache = createSmallPictureCache(3);
		let notifications = 0;
		const stop = cache.subscribe(() => {
			notifications += 1;
		});

		cache.keep("a", "data:image/png;base64,A");
		cache.keep("b", "data:image/png;base64,B");
		cache.keep("c", "data:image/png;base64,C");
		// Touch "a" so "b" becomes the oldest entry.
		cache.keep("a", "data:image/png;base64,A2");
		cache.keep("d", "data:image/png;base64,D");

		expect(cache.of("a")).toBe("data:image/png;base64,A2");
		expect(cache.of("b")).toBeUndefined();
		expect(cache.of("c")).toBe("data:image/png;base64,C");
		expect(cache.of("d")).toBe("data:image/png;base64,D");

		const beforeClear = notifications;
		cache.clear({ notify: false });
		expect(cache.of("a")).toBeUndefined();
		expect(notifications).toBe(beforeClear);

		stop();
	});

	it("builds content-keyed plans for inline images and safe local chat-attachment paths", () => {
		const first = { fileName: "image.png", dataB64: "AQID" };
		const sameContent = { fileName: "image-2.png", dataB64: "AQID" };
		const differentContent = { fileName: "image.png", dataB64: "BAUG" };

		const p1 = draftAttachmentPicturePlan(first);
		const p2 = draftAttachmentPicturePlan(sameContent);
		const p3 = draftAttachmentPicturePlan(differentContent);
		expect(p1?.kind).toBe("inline");
		expect(p1?.key).toBe(p2?.key);
		expect(p1?.key).not.toBe(p3?.key);
		// Keys stay compact and never retain large raw base64 payloads directly.
		const largeA = `${"A".repeat(150_000)}X${"A".repeat(150_000)}END1`;
		const largeB = `${"A".repeat(150_000)}Y${"A".repeat(150_000)}END2`;
		const pLargeA = draftAttachmentPicturePlan({
			fileName: "large.png",
			dataB64: largeA,
		});
		const pLargeB = draftAttachmentPicturePlan({
			fileName: "large.png",
			dataB64: largeB,
		});
		expect(pLargeA?.key.length).toBeLessThan(128);
		expect(pLargeA?.key).not.toBe(pLargeB?.key);

		// Local path images work unless received from Work or an unsafe UNC/device path.
		expect(
			draftAttachmentPicturePlan({
				fileName: "shot.png",
				path: "/app/chat-attachments/s1/1-shot.png",
			}),
		).toEqual({
			kind: "chat_attachment_path",
			key: "path:/app/chat-attachments/s1/1-shot.png",
			path: "/app/chat-attachments/s1/1-shot.png",
		});
		expect(
			draftAttachmentPicturePlan({
				fileName: "shot.png",
				path: "\\\\?\\C:\\chat-attachments\\1-shot.png",
			})?.kind,
		).toBe("chat_attachment_path");
		expect(
			draftAttachmentPicturePlan({
				fileName: "shot.png",
				path: "/work/received/shot.png",
				received: true,
			}),
		).toBeNull();
		expect(
			draftAttachmentPicturePlan({
				fileName: "shot.png",
				path: "\\\\server\\share\\shot.png",
			}),
		).toBeNull();
		expect(
			draftAttachmentPicturePlan({
				fileName: "notes.pdf",
				path: "/app/chat-attachments/s1/notes.pdf",
			}),
		).toBeNull();
	});

	it("deduplicates decodes, remembers undecodable images, supports path reads, and cancels on clear", async () => {
		let finishFirst: ((value: string | undefined) => void) | undefined;
		const decode = vi.fn(
			(dataB64: string, mediaType: string) =>
				new Promise<string | undefined>((resolve) => {
					if (dataB64 === "SLOW") {
						finishFirst = resolve;
						return;
					}
					if (dataB64 === "BROKEN") {
						resolve(undefined);
						return;
					}
					resolve(`data:image/png;base64,${mediaType}:${dataB64}`);
				}),
		);
		const readPath = vi.fn(async (path: string) => {
			if (path.endsWith("missing.png")) throw new Error("missing");
			if (path.endsWith("unavailable.png")) return undefined;
			return { mime: "image/png", dataB64: "LOCAL" };
		});
		const store = createDraftAttachmentPictureStore({
			limit: 4,
			decode,
			readPath,
		});
		let notifications = 0;
		store.subscribe(() => {
			notifications += 1;
		});

		const slow = { fileName: "slow.png", dataB64: "SLOW" };
		const broken = { fileName: "broken.png", dataB64: "BROKEN" };
		const pdf = { fileName: "spec.pdf", dataB64: "JVBERi0=" };
		const local = {
			fileName: "saved.png",
			path: "/app/chat-attachments/s/saved.png",
		};
		const missing = {
			fileName: "missing.png",
			path: "/app/chat-attachments/s/missing.png",
		};
		const unavailable = {
			fileName: "unavailable.png",
			path: "/app/chat-attachments/s/unavailable.png",
		};

		// Repeated ensure calls while in flight do not start duplicate decodes.
		store.ensure([slow, slow, broken, pdf, local, missing, unavailable]);
		store.ensure([slow, broken, pdf, local, missing, unavailable]);
		await vi.waitFor(() => {
			expect(store.pictureOf(local)).toBe(
				"data:image/png;base64,image/png:LOCAL",
			);
		});
		expect(decode).toHaveBeenCalledTimes(3); // slow, broken, local
		expect(readPath).toHaveBeenCalledTimes(3); // local, missing, unavailable

		// Undecodable and unreadable entries stay undefined and are not retried.
		store.ensure([broken, missing, unavailable]);
		await Promise.resolve();
		expect(decode).toHaveBeenCalledTimes(3);
		expect(readPath).toHaveBeenCalledTimes(3);
		expect(store.pictureOf(broken)).toBeUndefined();
		expect(store.pictureOf(pdf)).toBeUndefined();
		expect(store.pictureOf(missing)).toBeUndefined();
		expect(store.pictureOf(unavailable)).toBeUndefined();

		// Clearing cancels in-flight resolution and allows fresh decoding afterward.
		store.clear();
		const notificationsAtClear = notifications;
		finishFirst?.("data:image/png;base64,late");
		await Promise.resolve();
		expect(store.pictureOf(slow)).toBeUndefined();
		expect(notifications).toBe(notificationsAtClear);

		// Fresh ensure after clear decodes again cleanly.
		const fast = { fileName: "fast.png", dataB64: "FAST" };
		store.ensure([fast]);
		await vi.waitFor(() => {
			expect(store.pictureOf(fast)).toBe(
				"data:image/png;base64,image/png:FAST",
			);
		});
	});
});
