// @vitest-environment jsdom

import { beforeEach, expect, it, vi } from "vitest";
import { ExternalFileDropError } from "@/lib/files/externalFileDrop";
import { createTerminalClipboardPasteHandler } from "./terminalClipboardPaste";

const mocks = vi.hoisted(() => ({
	image: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ({
	readClipboardImage: mocks.image,
}));

beforeEach(() => {
	vi.clearAllMocks();
	mocks.image.mockResolvedValue({ dataB64: "aW1hZ2U=", ext: "png" });
});

it("uses the receiving session's file preparation for an SSH command inside a local pane", async () => {
	const prepareFiles = vi
		.fn()
		.mockResolvedValue(["/tmp/remote/pasted-image.png"]);
	const forwardUserInput = vi.fn();
	const onError = vi.fn();
	createTerminalClipboardPasteHandler({
		prepareFiles,
		canForwardText: () => true,
		refreshControlState: () => {},
		bracketedPasteMode: () => false,
		forwardUserInput,
		onError,
	})({
		clipboardData: { items: [], getData: () => "" },
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);
	await vi.waitFor(() => expect(forwardUserInput).toHaveBeenCalledOnce());
	expect(forwardUserInput).toHaveBeenCalledWith(
		"'/tmp/remote/pasted-image.png' ",
	);
	expect(prepareFiles).toHaveBeenCalledWith([
		{ fileName: "pasted-image.png", dataB64: "aW1hZ2U=" },
	]);
	expect(onError).not.toHaveBeenCalled();
});

it("types a picture saved on Windows by its path, in double quotes (#2521)", async () => {
	const forwardUserInput = vi.fn();
	createTerminalClipboardPasteHandler({
		prepareFiles: async () => [
			"C:\\Users\\a b\\AppData\\Local\\Temp\\agent-ide-drop-1\\0-pasted-image.png",
		],
		canForwardText: () => true,
		refreshControlState: () => {},
		bracketedPasteMode: () => false,
		forwardUserInput,
		onError: vi.fn(),
	})({
		clipboardData: { items: [], getData: () => "" },
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);
	await vi.waitFor(() =>
		expect(forwardUserInput).toHaveBeenCalledExactlyOnceWith(
			'"C:\\Users\\a b\\AppData\\Local\\Temp\\agent-ide-drop-1\\0-pasted-image.png" ',
		),
	);
});

// The save checks its own answer (sessionFileTransfer) and refuses one it
// can't type, such as a path that holds a line break.
it.each([
	{ cause: new Error("upload failed"), message: "upload failed" },
	{
		cause: new ExternalFileDropError("invalid_backend_result"),
		message: "invalid_backend_result",
	},
])(
	"forwards no input when the picture's save fails: $message",
	async ({ cause, message }) => {
		const prepareFiles = vi.fn().mockRejectedValueOnce(cause);
		const forwardUserInput = vi.fn();
		const onError = vi.fn();
		createTerminalClipboardPasteHandler({
			prepareFiles,
			canForwardText: () => true,
			refreshControlState: () => {},
			bracketedPasteMode: () => false,
			forwardUserInput,
			onError,
		})({
			clipboardData: { items: [], getData: () => "" },
			preventDefault() {},
			stopImmediatePropagation() {},
		} as unknown as ClipboardEvent);
		await vi.waitFor(() => expect(onError).toHaveBeenCalledOnce());
		expect(onError).toHaveBeenCalledWith(expect.objectContaining({ message }));
		expect(prepareFiles).toHaveBeenCalledWith([
			{ fileName: "pasted-image.png", dataB64: "aW1hZ2U=" },
		]);
		expect(forwardUserInput).not.toHaveBeenCalled();
	},
);
