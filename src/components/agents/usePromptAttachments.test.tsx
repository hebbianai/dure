// @vitest-environment jsdom
import { act, cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { usePromptAttachments } from "./usePromptAttachments";
import { useState } from "react";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { pastedFile, webkitClipboard } from "@/test/webkitPaste";

const ports = vi.hoisted(() => ({
	onError: vi.fn(),
	onAttach: vi.fn(),
	readClipboardFiles: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ({
	readClipboardFiles: ports.readClipboardFiles,
}));
function Input() {
	const [attachments, setAttachments] = useState<DroppedFilePayload[]>([]);
	const { inputProps } = usePromptAttachments({
		attachments, setAttachments,
		scope: "input", onError: ports.onError, onAttach: ports.onAttach,
	});
	return <><textarea {...inputProps} /><output>{attachments.map((file) => `${file.fileName}:${file.dataB64}`).join(",")}</output></>;
}
beforeEach(() => {
	vi.resetAllMocks();
	setDesktopPlatform("linux");
	ports.readClipboardFiles.mockResolvedValue([]);
});
afterEach(cleanup);

function paste(clipboard: Parameters<typeof webkitClipboard>[0]) {
	const box = screen.getByRole("textbox");
	const event = createEvent.paste(box, { clipboardData: webkitClipboard(clipboard) });
	fireEvent(box, event);
	return event;
}

it("leaves ordinary text insertion and selection to the browser", () => {
	render(<Input />);
	expect(paste({ data: { "text/plain": "words" } }).defaultPrevented).toBe(false);
	expect(screen.getByRole("status").textContent).toBe("");
});

it("leaves words copied with a picture of them to the browser, as words", async () => {
	render(<Input />);
	let event!: Event;
	await act(async () => {
		event = paste({
			files: [pastedFile("image.png", "image/png", [1])],
			data: { "text/plain": "42", "text/html": "<table><tr><td>42</td></tr></table>" },
		});
	});
	expect(event.defaultPrevented).toBe(false);
	expect(screen.getByRole("status").textContent).toBe("");
});

it("attaches pasted files by their own names, as a drop of them does, instead of typing their paths", async () => {
	render(<Input />);
	let event!: Event;
	await act(async () => {
		event = paste({ files: [pastedFile("report.pdf", "application/pdf", [1, 2]), pastedFile("notes.txt", "text/plain", [3])] });
	});
	expect(event.defaultPrevented).toBe(true);
	expect(screen.getByRole("status").textContent).toBe("report.pdf:AQI=,notes.txt:Aw==");
	// A picture copied alone, such as a screenshot, is a file too.
	await act(async () => { paste({ files: [pastedFile("image.png", "image/png", [4])] }); });
	expect(screen.getByRole("status").textContent).toBe("report.pdf:AQI=,notes.txt:Aw==,image.png:BA==");
	// Pastes and drops fill one draft, within one save's limits.
	await act(async () => { paste({ files: Array(3).fill(pastedFile("image.png", "image/png", [4])) }); });
	expect(ports.onError).toHaveBeenCalledWith(t("files.transfer.tooManyFiles"));
	expect(screen.getByRole("status").textContent).toBe("report.pdf:AQI=,notes.txt:Aw==,image.png:BA==");
});

it("decodes an accepted drop and reports batch rejection without replacing attachments", async () => {
	render(<Input />);
	const file = { name: "note.txt", size: 2, arrayBuffer: async () => new Uint8Array([1, 2]).buffer };
	await act(async () => { fireEvent.drop(screen.getByRole("textbox"), { dataTransfer: { types: ["Files"], files: [file] } }); });
	expect(screen.getByRole("status").textContent).toBe("note.txt:AQI=");
	await act(async () => { fireEvent.drop(screen.getByRole("textbox"), { dataTransfer: { types: ["Files"], files: Array(6).fill(file) } }); });
	expect(ports.onError).toHaveBeenCalledTimes(1);
	expect(screen.getByRole("status").textContent).toBe("note.txt:AQI=");
});

it("does not publish a pasted file read after unmount", async () => {
	let finish!: (bytes: ArrayBuffer) => void;
	const file = { name: "late.pdf", type: "application/pdf", size: 1, arrayBuffer: () => new Promise<ArrayBuffer>((resolve) => { finish = resolve; }) };
	const view = render(<Input />);
	paste({ files: [file] });
	view.unmount();
	await act(async () => { finish(new Uint8Array([1]).buffer); });
	expect(ports.onAttach).not.toHaveBeenCalled();
	expect(ports.onError).not.toHaveBeenCalled();
});

it("moves keyboard focus to the composer on drop so Enter submits immediately", async () => {
	render(<Input />);
	const composer = screen.getByRole("textbox");
	expect(document.activeElement).not.toBe(composer);
	const file = { name: "shot.png", size: 2, arrayBuffer: async () => new Uint8Array([1, 2]).buffer };
	await act(async () => { fireEvent.drop(composer, { dataTransfer: { types: ["Files"], files: [file] } }); });
	expect(document.activeElement).toBe(composer);
});

it("keeps the whole draft within one save's limits across drops, and names repeats apart", async () => {
	render(<Input />);
	const file = { name: "shot.png", size: 2, arrayBuffer: async () => new Uint8Array([1, 2]).buffer };
	const drop = (count: number) =>
		act(async () => {
			fireEvent.drop(screen.getByRole("textbox"), { dataTransfer: { types: ["Files"], files: Array(count).fill(file) } });
		});
	await drop(3);
	expect(screen.getByRole("status").textContent).toBe("shot.png:AQI=,shot-2.png:AQI=,shot-3.png:AQI=");
	// Three more would make six: the drop is refused as one, with the
	// translated reason, and the draft keeps what it had.
	await drop(3);
	expect(ports.onError).toHaveBeenCalledWith(t("files.transfer.tooManyFiles"));
	expect(screen.getByRole("status").textContent).toBe("shot.png:AQI=,shot-2.png:AQI=,shot-3.png:AQI=");
	await drop(2);
	expect(screen.getByRole("status").textContent).toBe(
		"shot.png:AQI=,shot-2.png:AQI=,shot-3.png:AQI=,shot-4.png:AQI=,shot-5.png:AQI=",
	);
});

function Reader({ scope = "input", unavailable, read, submitted }: {
	scope?: string | null;
	unavailable?: string;
	read: () => Promise<DroppedFilePayload[] | null>;
	submitted: () => void;
}) {
	const [attachments, setAttachments] = useState<DroppedFilePayload[]>([]);
	const { takeRead, deferSubmit } = usePromptAttachments({
		attachments, setAttachments, scope, unavailable,
		onError: ports.onError, onAttach: ports.onAttach, onReadyToSubmit: submitted,
	});
	return (
		<>
			<button type="button" onClick={() => takeRead(read())}>take</button>
			<button type="button" onClick={() => deferSubmit() || submitted()}>send</button>
			<output>{attachments.map((file) => `${file.fileName}:${file.dataB64}`).join(",")}</output>
		</>
	);
}

it("takes a file its caller reads itself as a file read in: within the draft's limits, named apart, held for by a Send, or not at all", async () => {
	const screenshot = { fileName: "screen.png", dataB64: "AQI=" };
	let reading: Promise<DroppedFilePayload[] | null> = Promise.resolve([screenshot]);
	const submitted = vi.fn();
	const reader = { read: () => reading, submitted };
	const view = render(<Reader {...reader} />);
	const take = async () => {
		fireEvent.click(screen.getByRole("button", { name: "take" }));
		await act(async () => {});
	};
	const send = () => fireEvent.click(screen.getByRole("button", { name: "send" }));
	await take();
	await take();
	expect(screen.getByRole("status").textContent).toBe("screen.png:AQI=,screen-2.png:AQI=");
	expect(ports.onAttach).toHaveBeenCalledTimes(2);
	for (let more = 0; more < 4; more += 1) await take();
	expect(ports.onError).toHaveBeenCalledWith(t("files.transfer.tooManyFiles"));
	expect(screen.getByRole("status").textContent?.split(",")).toHaveLength(5);

	// A Send asked for while the caller still reads waits, and goes once the
	// file is in.
	view.unmount();
	vi.resetAllMocks();
	let answer: (files: DroppedFilePayload[] | null) => void = () => {};
	const slow = () => {
		reading = new Promise((resolve) => {
			answer = resolve;
		});
	};
	slow();
	const held = render(<Reader {...reader} />);
	await take();
	send();
	expect(submitted).not.toHaveBeenCalled();
	await act(async () => answer([screenshot]));
	expect(screen.getByRole("status").textContent).toBe("screen.png:AQI=");
	expect(submitted).toHaveBeenCalledTimes(1);
	// A reading that came to nothing takes that Send with it.
	slow();
	await take();
	send();
	await act(async () => answer(null));
	expect(submitted).toHaveBeenCalledTimes(1);
	expect(ports.onError).not.toHaveBeenCalled();
	// With nothing on its way, a Send goes at once.
	send();
	expect(submitted).toHaveBeenCalledTimes(2);

	// Where the draft takes no files, it says why and takes none.
	held.unmount();
	vi.resetAllMocks();
	reading = Promise.resolve([screenshot]);
	render(<Reader {...reader} unavailable="No files here" />);
	await take();
	expect(ports.onError).toHaveBeenCalledWith("No files here");
	expect(screen.getByRole("status").textContent).toBe("");
	cleanup();
	vi.resetAllMocks();
	render(<Reader {...reader} scope={null} />);
	await take();
	expect(ports.onAttach).not.toHaveBeenCalled();
	expect(screen.getByRole("status").textContent).toBe("");
});

function HeldReader({ reading, accepts, submitted, held }: {
	reading: () => Promise<DroppedFilePayload[] | null>;
	accepts: () => boolean;
	submitted: () => void;
	held: boolean[];
}) {
	const [attachments, setAttachments] = useState<DroppedFilePayload[]>([]);
	const { takeRead, deferSubmit, submitHeld } = usePromptAttachments({
		attachments, setAttachments, scope: "input", accepts,
		onError: ports.onError, onAttach: ports.onAttach, onReadyToSubmit: submitted,
	});
	return (
		<>
			<button type="button" onClick={() => void takeRead(reading())}>take</button>
			<button type="button" onClick={() => deferSubmit() || submitted()}>send</button>
			<button type="button" onClick={() => held.push(submitHeld())}>held</button>
			<output>{attachments.map((file) => file.fileName).join(",")}</output>
		</>
	);
}

it("leaves out a file read for a draft that no longer takes it, and says whether a Send still waits for a file", async () => {
	let takes = true;
	let answer: (files: DroppedFilePayload[] | null) => void = () => {};
	const reading = () =>
		new Promise<DroppedFilePayload[] | null>((resolve) => {
			answer = resolve;
		});
	const held: boolean[] = [];
	const submitted = vi.fn();
	render(<HeldReader reading={reading} accepts={() => takes} submitted={submitted} held={held} />);
	const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
	const file = { fileName: "screen.png", dataB64: "AQI=" };
	click("take");
	click("held");
	click("send");
	click("held");
	expect(held).toEqual([false, true]);
	expect(submitted).not.toHaveBeenCalled();
	// The draft takes nothing more: the file is left out, with no word of it,
	takes = false;
	await act(async () => answer([file]));
	expect(screen.getByRole("status").textContent).toBe("");
	expect(ports.onAttach).not.toHaveBeenCalled();
	expect(ports.onError).not.toHaveBeenCalled();
	// and the Send that waited for it waits no longer.
	expect(submitted).toHaveBeenCalledTimes(1);
	click("held");
	expect(held).toEqual([false, true, false]);
	// A draft that takes files again takes the next one.
	takes = true;
	click("take");
	await act(async () => answer([file]));
	expect(screen.getByRole("status").textContent).toBe("screen.png");
	// A reading that came to nothing ends the wait of the Send it held.
	click("take");
	click("send");
	click("held");
	await act(async () => answer(null));
	click("held");
	expect(held.slice(3)).toEqual([true, false]);
	expect(submitted).toHaveBeenCalledTimes(1);
});

function Box({ submitted }: { submitted: () => void }) {
	const [attachments, setAttachments] = useState<
		Array<DroppedFilePayload & { mediaType: string; bytes: number }>
	>([]);
	const { inputProps, deferSubmit } = usePromptAttachments({
		attachments,
		setAttachments,
		scope: "input",
		onError: ports.onError,
		onAttach: ports.onAttach,
		onReadyToSubmit: submitted,
		keep: (payload, file) => ({
			...payload,
			mediaType: file.type,
			bytes: file.size,
		}),
	});
	return (
		<>
			<textarea {...inputProps} />
			<button type="button" onClick={() => deferSubmit() || submitted()}>
				send
			</button>
			<output>
				{attachments
					.map((file) => `${file.fileName}:${file.mediaType}:${file.bytes}`)
					.join(",")}
			</output>
		</>
	);
}

it("attaches copied files and screenshots via readClipboardFiles on Linux WebKitGTK and holds deferred submit (#3031)", async () => {
	let finishRead!: (payloads: DroppedFilePayload[]) => void;
	ports.readClipboardFiles.mockImplementationOnce(
		() =>
			new Promise<DroppedFilePayload[]>((resolve) => {
				finishRead = resolve;
			}),
	);
	const submitted = vi.fn();
	render(<Box submitted={submitted} />);
	const box = screen.getByRole("textbox");
	// WebKitGTK copied file: text/uri-list in types with stripped empty data.
	const pasteEvent = createEvent.paste(box, {
		clipboardData: {
			types: ["text/uri-list"],
			files: [],
			items: [],
			getData: () => "",
		},
	});
	fireEvent(box, pasteEvent);
	expect(pasteEvent.defaultPrevented).toBe(true);
	fireEvent.click(screen.getByRole("button", { name: "send" }));
	expect(submitted).not.toHaveBeenCalled();

	await act(async () => {
		finishRead([{ fileName: "report.pdf", dataB64: "AQI=" }]);
	});
	expect(screen.getByRole("status").textContent).toBe(
		"report.pdf:application/pdf:2",
	);
	expect(submitted).toHaveBeenCalledOnce();

	// Empty clipboard (types: []) does not fail or attach anything.
	ports.readClipboardFiles.mockResolvedValueOnce([]);
	await act(async () => {
		fireEvent.paste(box, {
			clipboardData: { types: [], files: [], items: [], getData: () => "" },
		});
	});
	expect(ports.onError).not.toHaveBeenCalled();

	// Native size-limit failure reports the translated drop error.
	ports.readClipboardFiles.mockRejectedValueOnce("file_too_large:big.pdf");
	await act(async () => {
		fireEvent.paste(box, {
			clipboardData: {
				types: ["text/uri-list"],
				files: [],
				items: [],
				getData: () => "",
			},
		});
	});
	expect(ports.onError).toHaveBeenCalledWith(
		t("files.transfer.fileTooLarge", { name: "big.pdf" }),
	);
});

function GuardedBox({
	scope,
	unavailable,
}: {
	scope: string | null;
	unavailable?: string;
}) {
	const [attachments, setAttachments] = useState<DroppedFilePayload[]>([]);
	const { inputProps } = usePromptAttachments({
		attachments,
		setAttachments,
		scope,
		unavailable,
		onError: ports.onError,
		onAttach: ports.onAttach,
	});
	return <textarea {...inputProps} />;
}

it("guards Linux native clipboard reads against null scope, unmount, and scope switches (#3031)", async () => {
	// Null scope without unavailable never invokes readClipboardFiles.
	const nullView = render(<GuardedBox scope={null} />);
	fireEvent.paste(screen.getByRole("textbox"), {
		clipboardData: {
			types: ["text/uri-list"],
			files: [],
			items: [],
			getData: () => "",
		},
	});
	expect(ports.readClipboardFiles).not.toHaveBeenCalled();
	nullView.unmount();

	// Stale unavailable paste settling after unmount does not call onError.
	let finishUnavailable!: (payloads: DroppedFilePayload[]) => void;
	ports.readClipboardFiles.mockImplementationOnce(
		() =>
			new Promise<DroppedFilePayload[]>((resolve) => {
				finishUnavailable = resolve;
			}),
	);
	const unavailableView = render(
		<GuardedBox scope="a" unavailable="No files here" />,
	);
	fireEvent.paste(screen.getByRole("textbox"), {
		clipboardData: {
			types: ["text/uri-list"],
			files: [],
			items: [],
			getData: () => "",
		},
	});
	unavailableView.unmount();
	await act(async () => {
		finishUnavailable([{ fileName: "report.pdf", dataB64: "AQI=" }]);
	});
	expect(ports.onError).not.toHaveBeenCalled();
});
