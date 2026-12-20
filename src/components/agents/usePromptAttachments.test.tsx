// @vitest-environment jsdom
import { act, cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { usePromptAttachments } from "./usePromptAttachments";
import { useState } from "react";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";

const ports = vi.hoisted(() => ({ onError: vi.fn() }));
function Input() {
	const [attachments, setAttachments] = useState<DroppedFilePayload[]>([]);
	const { inputProps } = usePromptAttachments({
		attachments, setAttachments,
		scope: "input", onError: ports.onError,
	});
	return <><textarea {...inputProps} /><output>{attachments.map((file) => `${file.fileName}:${file.dataB64}`).join(",")}</output></>;
}
beforeEach(() => { vi.resetAllMocks(); });
afterEach(cleanup);

const fileOf = (name: string, type: string, bytes: number[]) => ({
	name, type, size: bytes.length, arrayBuffer: async () => new Uint8Array(bytes).buffer,
});
/** A paste as the system WebKit delivers it: a copied file is listed only
 * as `Files`; a cell or a web page brings its words with a picture of them. */
function paste({ types, files, data = {} }: { types: string[]; files: { type: string }[]; data?: Record<string, string> }) {
	const box = screen.getByRole("textbox");
	const items = [
		...types.filter((type) => type.startsWith("text/")).map((type) => ({ kind: "string", type })),
		...files.map((file) => ({ kind: "file", type: file.type, getAsFile: () => file })),
	];
	const getData = (format: string) => data[format] ?? "";
	const event = createEvent.paste(box, { clipboardData: { types, files, items, getData } });
	fireEvent(box, event);
	return event;
}

it("leaves ordinary text insertion and selection to the browser", () => {
	render(<Input />);
	expect(paste({ types: ["text/plain"], files: [], data: { "text/plain": "words" } }).defaultPrevented).toBe(false);
	expect(screen.getByRole("status").textContent).toBe("");
});

it("leaves words copied with a picture of them to the browser, as words", async () => {
	render(<Input />);
	let event!: Event;
	await act(async () => {
		event = paste({
			types: ["Files", "text/plain", "text/html"],
			files: [fileOf("image.png", "image/png", [1])],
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
		event = paste({
			types: ["Files"],
			files: [fileOf("report.pdf", "application/pdf", [1, 2]), fileOf("notes.txt", "text/plain", [3])],
		});
	});
	expect(event.defaultPrevented).toBe(true);
	expect(screen.getByRole("status").textContent).toBe("report.pdf:AQI=,notes.txt:Aw==");
	// A picture copied alone, such as a screenshot, is a file too.
	await act(async () => { paste({ types: ["Files"], files: [fileOf("image.png", "image/png", [4])] }); });
	expect(screen.getByRole("status").textContent).toBe("report.pdf:AQI=,notes.txt:Aw==,image.png:BA==");
	// Pastes and drops fill one draft, within one save's limits.
	await act(async () => { paste({ types: ["Files"], files: Array(3).fill(fileOf("image.png", "image/png", [4])) }); });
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
	paste({ types: ["Files"], files: [file] });
	view.unmount();
	await act(async () => { finish(new Uint8Array([1]).buffer); });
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
