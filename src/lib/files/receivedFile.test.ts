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
	openPath: vi.fn(async (_path: string) => {}),
	revealItemInDir: vi.fn<
		typeof import("@tauri-apps/plugin-opener")["revealItemInDir"]
	>(async () => {}),
}));

vi.mock("@/lib/ipc/system", () => ({
	saveReceivedFile: mocks.saveReceivedFile,
}));
vi.mock("@/lib/files/localFilePresentation", () => ({
	presentLocalFile: mocks.presentLocalFile,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
	openPath: mocks.openPath,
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
		expect(mocks.openPath).not.toHaveBeenCalled();
		await showReceivedFile("movie.mp4", new Uint8Array([0]), "default");
		expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(path);
		mocks.saveReceivedFile.mockResolvedValue({ path: "/tmp/tool", kind: "binary" });
		await showReceivedFile("tool", new Uint8Array([0]), "default");
		expect(mocks.openPath).toHaveBeenCalledTimes(1);
		expect(mocks.revealItemInDir).toHaveBeenCalledWith("/tmp/tool");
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
