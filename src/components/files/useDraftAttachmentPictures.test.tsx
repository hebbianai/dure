// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { useDraftAttachmentPictures } from "@/components/files/useDraftAttachmentPictures";
import type { DraftAttachmentPictureSource } from "@/lib/files/draftAttachmentPictures";
import { t } from "@/lib/i18n";
import { stubSmallPictureDrawing } from "@/test/smallPictureStub";

function Harness({
	attachments,
	note = "",
	onRemove,
	readPath,
}: {
	attachments: readonly DraftAttachmentPictureSource[];
	note?: string;
	onRemove?: (index: number) => void;
	readPath?: (path: string) => Promise<{ mime: string; dataB64: string }>;
}) {
	const pictureOf = useDraftAttachmentPictures(attachments, { readPath });
	return (
		<div>
			<span data-testid="note">{note}</span>
			<ChatComposerAttachments
				attachments={attachments}
				onRemove={onRemove}
				pictureOf={pictureOf}
			/>
		</div>
	);
}

let restoreDrawing: (() => void) | undefined;

afterEach(() => {
	restoreDrawing?.();
	restoreDrawing = undefined;
	cleanup();
});

describe("useDraftAttachmentPictures", () => {
	it("shows thumbnails for pasted/attached images, keeps chips for non-images, and avoids re-decoding on re-renders", async () => {
		const stub = stubSmallPictureDrawing();
		restoreDrawing = stub.restore;
		const { decoded } = stub;
		const onRemove = vi.fn();
		const attachments: DraftAttachmentPictureSource[] = [
			{ fileName: "screenshot.png", dataB64: "QUJD" },
			{ fileName: "report.pdf", dataB64: "JVBERi0=" },
			{ fileName: "main.rs", dataB64: "Zm4gbWFpbigpIHt9" },
		];

		const view = render(
			<Harness attachments={attachments} onRemove={onRemove} note="first" />,
		);

		const img = await screen.findByRole("img", { name: "screenshot.png" });
		expect(img.getAttribute("title")).toBe("screenshot.png");
		expect(img.closest('[data-slot="attachment-picture"]')).not.toBeNull();
		expect(
			document.querySelectorAll('[data-slot="attachment-chip"]'),
		).toHaveLength(2);
		expect(screen.getByText("report.pdf")).toBeTruthy();
		expect(screen.getByText("main.rs")).toBeTruthy();
		expect(decoded).toHaveLength(1);

		// Typing / re-rendering with the same draft attachments does not re-decode.
		view.rerender(
			<Harness
				attachments={[...attachments]}
				onRemove={onRemove}
				note="second"
			/>,
		);
		await act(async () => {
			await Promise.resolve();
		});
		expect(decoded).toHaveLength(1);

		// Remove button on thumbnail stays accessible and removes the right index.
		fireEvent.click(
			screen.getAllByRole("button", {
				name: t("agents.chat.attachmentRemove"),
			})[0] as HTMLElement,
		);
		expect(onRemove).toHaveBeenCalledWith(0);
	});

	it("updates thumbnail when a removed image is replaced with different bytes under the same filename", async () => {
		const stub = stubSmallPictureDrawing();
		restoreDrawing = stub.restore;
		const view = render(
			<Harness attachments={[{ fileName: "image.png", dataB64: "QUFB" }]} />,
		);
		const firstImg = await screen.findByRole("img", { name: "image.png" });
		const firstSrc = firstImg.getAttribute("src");
		expect(firstSrc).toContain("QUFB");

		view.rerender(<Harness attachments={[]} />);
		expect(screen.queryByRole("img", { name: "image.png" })).toBeNull();

		view.rerender(
			<Harness attachments={[{ fileName: "image.png", dataB64: "QkJC" }]} />,
		);
		await vi.waitFor(() => {
			expect(
				screen.getByRole("img", { name: "image.png" }).getAttribute("src"),
			).toContain("QkJC");
		});
	});

	it("falls back to a filename chip for undecodable images and previews safe local path images", async () => {
		const stub = stubSmallPictureDrawing((src) =>
			src.includes("BADBYTES") ? new Error("corrupt") : [320, 200],
		);
		restoreDrawing = stub.restore;
		const { decoded } = stub;
		const readPath = vi.fn(async () => ({
			mime: "image/png",
			dataB64: "TE9DQUw=",
		}));
		const attachments: DraftAttachmentPictureSource[] = [
			{ fileName: "corrupt.png", dataB64: "BADBYTES" },
			{ fileName: "saved.png", path: "/app/chat-attachments/s1/saved.png" },
			{
				fileName: "from-work.png",
				path: "/work/received/from-work.png",
				received: true,
			},
		];

		render(<Harness attachments={attachments} readPath={readPath} />);

		const localImg = await screen.findByRole("img", { name: "saved.png" });
		expect(localImg.closest('[data-slot="attachment-picture"]')).not.toBeNull();
		expect(readPath).toHaveBeenCalledExactlyOnceWith(
			"/app/chat-attachments/s1/saved.png",
		);
		// Corrupt and Work-received images remain filename chips.
		expect(screen.getByText("corrupt.png")).toBeTruthy();
		expect(screen.getByText("from-work.png")).toBeTruthy();
		expect(
			document.querySelectorAll('[data-slot="attachment-chip"]'),
		).toHaveLength(2);
		expect(decoded).toHaveLength(1);
	});
});
