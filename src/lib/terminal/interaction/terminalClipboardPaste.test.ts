// @vitest-environment jsdom

import { beforeEach, expect, it, vi } from "vitest";
import { ExternalFileDropError } from "@/lib/files/externalFileDrop";
import { createTerminalClipboardPasteHandler } from "./terminalClipboardPaste";

const mocks = vi.hoisted(() => ({
	image: vi.fn(),
	text: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ({
	readClipboardImage: mocks.image,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	readText: mocks.text,
}));

beforeEach(() => {
	vi.clearAllMocks();
	mocks.image.mockResolvedValue({ dataB64: "aW1hZ2U=", ext: "png" });
	mocks.text.mockResolvedValue(null);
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

it("saves copied files through pastedFiles and types their quoted paths without reading the OS clipboard icon (#3031)", async () => {
	const pdf = new File([new Uint8Array([1, 2])], "report.pdf", {
		type: "application/pdf",
	});
	const notes = new File([new Uint8Array([3])], "notes.txt", {
		type: "text/plain",
	});
	const prepareFiles = vi
		.fn()
		.mockResolvedValue(["/tmp/drop/0-report.pdf", "/tmp/drop/1-notes.txt"]);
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
		clipboardData: {
			types: ["Files"],
			files: [pdf, notes],
			items: [],
			getData: () => "",
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);

	await vi.waitFor(() => expect(forwardUserInput).toHaveBeenCalledOnce());
	expect(prepareFiles).toHaveBeenCalledWith([
		{ fileName: "report.pdf", dataB64: "AQI=" },
		{ fileName: "notes.txt", dataB64: "Aw==" },
	]);
	expect(forwardUserInput).toHaveBeenCalledWith(
		"'/tmp/drop/0-report.pdf' '/tmp/drop/1-notes.txt' ",
	);
	expect(mocks.image).not.toHaveBeenCalled();
	expect(mocks.text).not.toHaveBeenCalled();
	expect(onError).not.toHaveBeenCalled();
});

it("pastes a copied spreadsheet cell as text rather than its preview picture (#3031)", async () => {
	const preview = new File([new Uint8Array([4])], "image.png", {
		type: "image/png",
	});
	mocks.text.mockResolvedValue("42");
	const prepareFiles = vi.fn();
	const forwardUserInput = vi.fn();

	createTerminalClipboardPasteHandler({
		prepareFiles,
		canForwardText: () => true,
		refreshControlState: () => {},
		textPasteEncoding: "host",
		bracketedPasteMode: () => false,
		forwardUserInput,
		onError: vi.fn(),
	})({
		clipboardData: {
			types: ["Files", "text/plain", "text/html"],
			files: [preview],
			items: [{ type: "image/png", getAsFile: () => preview }],
			getData: (format: string) => (format === "text/plain" ? "42" : ""),
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);

	await vi.waitFor(() => expect(forwardUserInput).toHaveBeenCalledOnce());
	expect(forwardUserInput).toHaveBeenCalledWith("42");
	expect(prepareFiles).not.toHaveBeenCalled();
	expect(mocks.image).not.toHaveBeenCalled();
});

it("reports an unreadable pasted file through onError without forwarding input (#3031)", async () => {
	const gone = {
		name: "vanished.pdf",
		type: "application/pdf",
		size: 1,
		arrayBuffer: () =>
			Promise.reject(new DOMException("Not readable", "NotReadableError")),
	} as unknown as File;
	const prepareFiles = vi.fn();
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
		clipboardData: {
			types: ["Files"],
			files: [gone],
			items: [],
			getData: () => "",
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);

	await vi.waitFor(() => expect(onError).toHaveBeenCalledOnce());
	expect(onError).toHaveBeenCalledWith(
		expect.objectContaining({ code: "invalid_file", fileName: "vanished.pdf" }),
	);
	expect(prepareFiles).not.toHaveBeenCalled();
	expect(forwardUserInput).not.toHaveBeenCalled();
});
