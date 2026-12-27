// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	ChatComposerAttachments,
	ChatMessageFiles,
} from "@/components/agents/chat/ChatAttachments";
import { t } from "@/lib/i18n";

afterEach(cleanup);

const icon = (chip: Element) =>
	chip.querySelector("svg")?.getAttribute("class") ?? "";

describe("attached files", () => {
	it("marks an image as an image and any other file as a file", () => {
		const onRemove = vi.fn();
		render(
			<ChatComposerAttachments
				attachments={[
					{ fileName: "pasted-image.png", dataB64: "AQI=" },
					{ fileName: "build.log", dataB64: "Aw==" },
				]}
				onRemove={onRemove}
			/>,
		);
		const [image, file] = Array.from(
			document.querySelectorAll('[data-slot="attachment-chip"]'),
		);
		expect(icon(image as Element)).toContain("lucide-image");
		expect(icon(file as Element)).toContain("lucide-file");
		fireEvent.click(
			screen.getAllByRole("button", {
				name: t("agents.chat.attachmentRemove"),
			})[1] as HTMLElement,
		);
		expect(onRemove).toHaveBeenCalledWith(1);
	});

	it("shows a file as its own small picture where the caller has one, called by its name, with the same way out", () => {
		const onRemove = vi.fn();
		render(
			<ChatComposerAttachments
				attachments={[
					{ fileName: "build.log", dataB64: "Aw==" },
					{ fileName: "screen.png", dataB64: "AQI=" },
				]}
				onRemove={onRemove}
				pictureOf={(file) =>
					file.fileName === "screen.png" ? "data:image/png;base64,AQI=" : undefined
				}
			/>,
		);
		const picture = screen.getByRole("img", { name: "screen.png" });
		expect(picture.getAttribute("src")).toBe("data:image/png;base64,AQI=");
		expect(screen.queryByText("screen.png")).toBeNull();
		expect(document.querySelectorAll('[data-slot="attachment-chip"]')).toHaveLength(1);
		fireEvent.click(
			screen.getAllByRole("button", {
				name: t("agents.chat.attachmentRemove"),
			})[1] as HTMLElement,
		);
		expect(onRemove).toHaveBeenCalledWith(1);
		// While the files can't be taken out, neither can the picture.
		cleanup();
		render(
			<ChatComposerAttachments
				attachments={[{ fileName: "screen.png", dataB64: "AQI=" }]}
				pictureOf={() => "data:image/png;base64,AQI="}
			/>,
		);
		expect(screen.getByRole("img", { name: "screen.png" })).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") }),
		).toBeNull();
	});

	it("says why a file could not be added in one line inside the composer, files or none", () => {
		render(
			<ChatComposerAttachments
				attachments={[]}
				error={t("files.transfer.tooManyFiles")}
				onRemove={() => {}}
			/>,
		);
		const line = screen.getByRole("alert");
		expect(line.textContent).toBe(t("files.transfer.tooManyFiles"));
		expect(line.tagName).toBe("P");
		cleanup();
		const { container } = render(
			<ChatComposerAttachments attachments={[]} onRemove={() => {}} />,
		);
		expect(container.childElementCount).toBe(0);
	});

	it("says what is happening to the files at the end of their row, and offers no removal while it can't be done", () => {
		const status = t("agents.chat.attachmentUploading", { host: "devbox" });
		render(
			<ChatComposerAttachments
				attachments={[{ fileName: "before.png", dataB64: "AQI=" }]}
				status={status}
			/>,
		);
		const row = document.querySelector('[data-slot="chat-composer-attachments"]');
		expect(screen.getByRole("status").textContent).toBe(status);
		expect(row?.lastElementChild?.lastElementChild).toBe(screen.getByRole("status"));
		expect(
			screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") }),
		).toBeNull();
	});

	it("lists a sent message's other files by name, to save but not to remove", () => {
		render(
			<ChatMessageFiles
				align="start"
				files={[{ fileName: "1-build.log", path: "/tmp/drop/1-build.log" }]}
			/>,
		);
		expect(screen.getByText("1-build.log")).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") })).toBeNull();
		// A file on this computer can be saved elsewhere, and shown where it sits (#3114).
		expect(screen.getByRole("button", { name: t("common.save") })).toBeTruthy();
		expect(screen.getByRole("button", { name: t("files.message.more") })).toBeTruthy();
	});
});
