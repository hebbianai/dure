// @vitest-environment jsdom

import { beforeEach, expect, it, vi } from "vitest";
import { ExternalFileDropError } from "@/lib/files/externalFileDrop";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import {
	createTerminalClipboardPasteHandler,
	preparePasteText,
} from "./terminalClipboardPaste";

const mocks = vi.hoisted(() => ({
	clipboardFiles: vi.fn(),
	text: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ({
	readClipboardFiles: mocks.clipboardFiles,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	readText: mocks.text,
}));

const pictureBytes = new Uint8Array([0x69, 0x6d, 0x61, 0x67, 0x65]); // "aW1hZ2U="

function pastedPictureFile(name = "image.png") {
	return new File([pictureBytes], name, { type: "image/png" });
}

beforeEach(() => {
	vi.clearAllMocks();
	setDesktopPlatform("macos");
	mocks.clipboardFiles.mockResolvedValue([]);
	mocks.text.mockResolvedValue(null);
});

it("uses the receiving session's file preparation for an SSH command inside a local pane", async () => {
	const prepareFiles = vi
		.fn()
		.mockResolvedValue(["/tmp/remote/image.png"]);
	const forwardUserInput = vi.fn();
	const onError = vi.fn();
	const picture = pastedPictureFile();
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
			files: [picture],
			items: [{ type: "image/png", getAsFile: () => picture }],
			getData: () => "",
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);
	await vi.waitFor(() => expect(forwardUserInput).toHaveBeenCalledOnce());
	expect(forwardUserInput).toHaveBeenCalledWith(
		"'/tmp/remote/image.png' ",
	);
	expect(prepareFiles).toHaveBeenCalledWith([
		{ fileName: "image.png", dataB64: "aW1hZ2U=" },
	]);
	expect(onError).not.toHaveBeenCalled();
});

it("types a picture saved on Windows by its path, in double quotes (#2521)", async () => {
	setDesktopPlatform("windows");
	const forwardUserInput = vi.fn();
	const picture = pastedPictureFile();
	createTerminalClipboardPasteHandler({
		prepareFiles: async () => [
			"C:\\Users\\a b\\AppData\\Local\\Temp\\agent-ide-drop-1\\0-image.png",
		],
		canForwardText: () => true,
		refreshControlState: () => {},
		bracketedPasteMode: () => false,
		forwardUserInput,
		onError: vi.fn(),
	})({
		clipboardData: {
			types: ["Files"],
			files: [picture],
			items: [{ type: "image/png", getAsFile: () => picture }],
			getData: () => "",
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);
	await vi.waitFor(() =>
		expect(forwardUserInput).toHaveBeenCalledExactlyOnceWith(
			'"C:\\Users\\a b\\AppData\\Local\\Temp\\agent-ide-drop-1\\0-image.png" ',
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
		const picture = pastedPictureFile();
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
				files: [picture],
				items: [{ type: "image/png", getAsFile: () => picture }],
				getData: () => "",
			},
			preventDefault() {},
			stopImmediatePropagation() {},
		} as unknown as ClipboardEvent);
		await vi.waitFor(() => expect(onError).toHaveBeenCalledOnce());
		expect(onError).toHaveBeenCalledWith(expect.objectContaining({ message }));
		expect(prepareFiles).toHaveBeenCalledWith([
			{ fileName: "image.png", dataB64: "aW1hZ2U=" },
		]);
		expect(forwardUserInput).not.toHaveBeenCalled();
	},
);

it("saves copied files through pastedFiles and types their quoted paths without native IPC (#3031)", async () => {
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
	expect(mocks.clipboardFiles).not.toHaveBeenCalled();
	expect(mocks.text).not.toHaveBeenCalled();
	expect(onError).not.toHaveBeenCalled();
});

it("pastes a copied spreadsheet cell as text directly from the event without native IPC (#3031)", async () => {
	const preview = new File([new Uint8Array([4])], "image.png", {
		type: "image/png",
	});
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
	expect(mocks.clipboardFiles).not.toHaveBeenCalled();
	expect(mocks.text).not.toHaveBeenCalled();
});

it("reads copied files and screenshots via readClipboardFiles on Linux WebKitGTK (#3031)", async () => {
	setDesktopPlatform("linux");
	mocks.clipboardFiles.mockResolvedValueOnce([
		{ fileName: "report.pdf", dataB64: "AQI=" },
	]);
	const prepareFiles = vi
		.fn()
		.mockResolvedValue(["/tmp/drop/0-report.pdf"]);
	const forwardUserInput = vi.fn();
	const onError = vi.fn();

	// Nautilus copied file: WebKitGTK exposes text/uri-list with empty data.
	createTerminalClipboardPasteHandler({
		prepareFiles,
		canForwardText: () => true,
		refreshControlState: () => {},
		textPasteEncoding: "host",
		bracketedPasteMode: () => false,
		forwardUserInput,
		onError,
	})({
		clipboardData: {
			types: ["text/uri-list"],
			files: [],
			items: [],
			getData: () => "",
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);

	await vi.waitFor(() => expect(forwardUserInput).toHaveBeenCalledOnce());
	expect(mocks.clipboardFiles).toHaveBeenCalledOnce();
	expect(prepareFiles).toHaveBeenCalledWith([
		{ fileName: "report.pdf", dataB64: "AQI=" },
	]);
	expect(forwardUserInput).toHaveBeenCalledWith("'/tmp/drop/0-report.pdf' ");
	expect(onError).not.toHaveBeenCalled();
});

it("falls back to readText for HTML-only spreadsheet cells on Linux WebKitGTK (#3031)", async () => {
	setDesktopPlatform("linux");
	mocks.text.mockResolvedValueOnce("42");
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
			types: ["text/html"],
			files: [],
			items: [],
			getData: (format: string) =>
				format === "text/html" ? "<table><tr><td>42</td></tr></table>" : "",
		},
		preventDefault() {},
		stopImmediatePropagation() {},
	} as unknown as ClipboardEvent);

	await vi.waitFor(() => expect(forwardUserInput).toHaveBeenCalledOnce());
	expect(forwardUserInput).toHaveBeenCalledWith("42");
	expect(mocks.clipboardFiles).not.toHaveBeenCalled();
	expect(prepareFiles).not.toHaveBeenCalled();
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

it("normalizes newlines and wraps bracketed paste text", () => {
	expect(preparePasteText("a\r\nb\nc", false)).toBe("a\rb\rc");
	expect(preparePasteText("ls", true)).toBe("\x1b[200~ls\x1b[201~");
	expect(preparePasteText("ls", false)).toBe("ls");
});
