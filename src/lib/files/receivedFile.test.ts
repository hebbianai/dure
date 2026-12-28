import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	saveReceivedFile:
		vi.fn<typeof import("@/lib/ipc/system")["saveReceivedFile"]>(),
	presentLocalFile: vi.fn<
		typeof import("@/lib/files/localFilePresentation")["presentLocalFile"]
	>(async () => ({
		label: "win-presentation",
		file: { source: "local", path: "" },
		reused: false,
	})),
	openReceivedVideo: vi.fn(async () => {}),
	revealItemInDir: vi.fn<
		typeof import("@tauri-apps/plugin-opener")["revealItemInDir"]
	>(async () => {}),
}));

vi.mock("@/lib/ipc/system", () => ({
	saveReceivedFile: mocks.saveReceivedFile,
	openReceivedVideo: mocks.openReceivedVideo,
}));
vi.mock("@/lib/files/localFilePresentation", () => ({
	presentLocalFile: mocks.presentLocalFile,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
	revealItemInDir: mocks.revealItemInDir,
}));

import { showReceivedFile } from "@/lib/files/receivedFile";

beforeEach(() => vi.clearAllMocks());

describe("showReceivedFile", () => {
	it("shows a kind the file window shows there, only to read", async () => {
		mocks.saveReceivedFile.mockResolvedValue({
			path: "/tmp/dure-received-x/plan.md",
			kind: "markdown",
		});
		await showReceivedFile("plan.md", new TextEncoder().encode("# Plan"));
		expect(mocks.saveReceivedFile).toHaveBeenCalledWith({
			fileName: "plan.md",
			dataB64: "IyBQbGFu",
		});
		expect(mocks.presentLocalFile).toHaveBeenCalledExactlyOnceWith(
			"/tmp/dure-received-x/plan.md",
			undefined,
			{ readOnly: true },
		);
		expect(mocks.revealItemInDir).not.toHaveBeenCalled();
	});

	it("opens a saved video in the default app only on explicit request", async () => {
		const path = "/tmp/dure-received-x/movie.mp4";
		mocks.saveReceivedFile.mockResolvedValue({ path, kind: "video" });
		await showReceivedFile("movie.mp4", new Uint8Array([0]));
		expect(mocks.openReceivedVideo).not.toHaveBeenCalled();
		await showReceivedFile("movie.mp4", new Uint8Array([0]), "default");
		expect(mocks.openReceivedVideo).toHaveBeenCalledExactlyOnceWith({
			fileName: "movie.mp4",
			dataB64: "AA==",
		});
		expect(mocks.saveReceivedFile).toHaveBeenCalledTimes(1);
		expect(mocks.presentLocalFile).toHaveBeenCalledTimes(1);
	});

	it("shows any other kind in its folder and never opens it", async () => {
		mocks.saveReceivedFile.mockResolvedValue({
			path: "/home/me/Downloads/tool.zip",
			kind: "binary",
		});
		await showReceivedFile("tool.zip", new Uint8Array([80, 75, 3, 4]));
		expect(mocks.revealItemInDir).toHaveBeenCalledExactlyOnceWith(
			"/home/me/Downloads/tool.zip",
		);
		expect(mocks.presentLocalFile).not.toHaveBeenCalled();
	});
});
