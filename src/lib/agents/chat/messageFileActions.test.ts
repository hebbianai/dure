import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	save: vi.fn(),
	reveal: vi.fn(),
	saveFileAs: vi.fn(),
	copyFileAs: vi.fn(),
	saveReceivedCopy: vi.fn(),
	share: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: mocks.save }));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: mocks.reveal }));
vi.mock("@/lib/ipc/system", () => ({
	saveFileAs: mocks.saveFileAs,
	copyFileAs: mocks.copyFileAs,
	saveReceivedCopy: mocks.saveReceivedCopy,
}));
vi.mock("@/lib/platform/share", () => ({ shareFileAtPointer: mocks.share }));

import {
	copyPicture,
	saveMessageFile,
	savePicture,
	shareMessageFile,
	sharePicture,
} from "@/lib/agents/chat/messageFileActions";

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
		expect(mocks.saveReceivedCopy).not.toHaveBeenCalled();
		expect(mocks.share).toHaveBeenLastCalledWith("/attachments/s1/shot.png");

		mocks.saveReceivedCopy.mockResolvedValue("/tmp/dure-1/board.png");
		await sharePicture({ fileName: "board.png" }, png);
		expect(mocks.saveReceivedCopy).toHaveBeenCalledWith({ fileName: "board.png", dataB64: "iVBORw0K" });
		expect(mocks.share).toHaveBeenLastCalledWith("/tmp/dure-1/board.png");
	});

	it("shares a file with no path here from a copy of the bytes it reads only then", async () => {
		const read = vi.fn(async () => "UEsDBA==");
		await shareMessageFile({ path: "/Users/me/report.zip", fileName: "report.zip" });
		expect(mocks.saveReceivedCopy).not.toHaveBeenCalled();
		mocks.saveReceivedCopy.mockResolvedValue("/tmp/dure-2/report.zip");
		await shareMessageFile({ fileName: "report.zip", read });
		expect(mocks.saveReceivedCopy).toHaveBeenCalledWith({ fileName: "report.zip", dataB64: "UEsDBA==" });
		expect(mocks.share).toHaveBeenLastCalledWith("/tmp/dure-2/report.zip");
	});

	it("saves a file here by its path, so none of its bytes are read or written here", async () => {
		mocks.save.mockResolvedValue("/Users/me/Desktop/report.xlsx");
		await expect(saveMessageFile({ fileName: "report.xlsx", path: "/a/report.xlsx" })).resolves.toBe(true);
		expect(mocks.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: "report.xlsx" }));
		expect(mocks.copyFileAs).toHaveBeenCalledWith("/a/report.xlsx", "/Users/me/Desktop/report.xlsx");
		expect(mocks.saveFileAs).not.toHaveBeenCalled();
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
		const [[[item]]] = write.mock.calls as unknown as [[StubItem]][];
		resolve(png);
		const blob = await item.items["image/png"];
		expect(blob.type).toBe("image/png");
		expect(new Uint8Array(await blob.arrayBuffer())).toEqual(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a]));
		await pending;
	});
});
