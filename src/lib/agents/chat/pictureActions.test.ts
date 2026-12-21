import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	save: vi.fn(),
	reveal: vi.fn(),
	saveFileAs: vi.fn(),
	saveTempFiles: vi.fn(),
	share: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: mocks.save }));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: mocks.reveal }));
vi.mock("@/lib/ipc/system", () => ({ saveFileAs: mocks.saveFileAs, saveTempFiles: mocks.saveTempFiles }));
vi.mock("@/lib/platform/share", () => ({ shareFileAtPointer: mocks.share }));

import { copyPicture, savePicture, sharePicture } from "@/lib/agents/chat/pictureActions";

const png = { mime: "image/png", dataB64: "iVBORw0K" };

describe("picture actions", () => {
	beforeEach(() => {
		for (const mock of Object.values(mocks)) mock.mockReset();
	});
	afterEach(() => vi.unstubAllGlobals());

	it("saves the message's bytes where the save dialog points, under the picture's name and format", async () => {
		mocks.save.mockResolvedValue("/Users/me/Desktop/board.png");
		await expect(savePicture({ fileName: "board.png" }, png)).resolves.toBe(true);
		expect(mocks.save).toHaveBeenCalledWith({
			defaultPath: "board.png",
			filters: [{ name: "PNG", extensions: ["png"] }],
		});
		expect(mocks.saveFileAs).toHaveBeenCalledWith("/Users/me/Desktop/board.png", "iVBORw0K");
	});

	it("writes nothing when the save dialog is cancelled", async () => {
		mocks.save.mockResolvedValue(null);
		await expect(savePicture({ pasteId: 2 }, png)).resolves.toBe(false);
		expect(mocks.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: "image-2.png" }));
		expect(mocks.saveFileAs).not.toHaveBeenCalled();
	});

	it("shares a picture's own file, or a private copy when it has none here", async () => {
		await sharePicture({ path: "/attachments/s1/shot.png" }, png);
		expect(mocks.saveTempFiles).not.toHaveBeenCalled();
		expect(mocks.share).toHaveBeenLastCalledWith("/attachments/s1/shot.png");

		mocks.saveTempFiles.mockResolvedValue(["/tmp/dure-1/board.png"]);
		await sharePicture({ fileName: "board.png" }, png);
		expect(mocks.saveTempFiles).toHaveBeenCalledWith([{ fileName: "board.png", dataB64: "iVBORw0K" }]);
		expect(mocks.share).toHaveBeenLastCalledWith("/tmp/dure-1/board.png");
	});

	it("starts the clipboard write at once with the picture as PNG to follow", async () => {
		const write = vi.fn(async () => {});
		class StubItem {
			constructor(readonly items: Record<string, Promise<Blob>>) {}
		}
		vi.stubGlobal("ClipboardItem", StubItem);
		vi.stubGlobal("navigator", { clipboard: { write } });
		let resolve!: (image: typeof png) => void;
		const pending = copyPicture(new Promise((done) => (resolve = done)));
		expect(write).toHaveBeenCalledTimes(1);
		const [[[item]]] = write.mock.calls as unknown as [[[StubItem]]][];
		resolve(png);
		const blob = await item.items["image/png"];
		expect(blob.type).toBe("image/png");
		expect(new Uint8Array(await blob.arrayBuffer())).toEqual(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a]));
		await pending;
	});
});
