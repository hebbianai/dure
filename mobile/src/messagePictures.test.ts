import { describe, expect, it, vi } from "vitest";
import type { ChatImages } from "./chatImagesView";
import type { ConversationImage } from "./conversationEntryWire";
import { messagePictures, picturesKey } from "./messagePictures";
import type { PromptPicture } from "./promptPictures";
import type { HeldFiles } from "./sentPictures";

const held: PromptPicture = {
	id: "p0",
	mediaType: "image/png",
	dataB64: "iVBORw0K",
};
const attached: ConversationImage = { record: 512, index: 1, attached: true };
const inline: ConversationImage = {
	record: 512,
	index: 0,
	media_type: "image/png",
	byte_size: 8,
};

function images() {
	const render = vi.fn(
		(
			_conversation: string | undefined,
			_asked: readonly ConversationImage[],
			leading: readonly HTMLElement[] = [],
		) => {
			const holder = document.createElement("div");
			holder.append(...leading);
			return holder;
		},
	);
	return {
		render,
		view: { render, prune: vi.fn(), dispose: vi.fn() } satisfies ChatImages,
	};
}

const chip = (name: string) => ({ path: `/a/${name}`, name, label: name });

const files = (overrides: Partial<HeldFiles> = {}): HeldFiles => ({
	pictures: [],
	labels: [],
	asked: [],
	others: [],
	...overrides,
});

describe("a message's pictures", () => {
	it("shows what this phone holds first, then asks for the computer's pictures in one row", () => {
		const { render, view } = images();
		const row = messagePictures(
			view,
			"conversation-1",
			[inline],
			files({ pictures: [held], asked: [attached] }),
		);
		expect(render).toHaveBeenCalledWith(
			"conversation-1",
			[attached, inline],
			[expect.objectContaining({ className: "chat__image chat__image--local" })],
		);
		expect(row?.querySelectorAll(".chat__image--local")).toHaveLength(1);
	});

	it("draws only what the phone holds when the computer shows nothing", () => {
		const { render, view } = images();
		expect(
			messagePictures(view, "conversation-1", [], files({ pictures: [held] }))
				?.className,
		).toBe("chat__images");
		expect(
			messagePictures(view, "conversation-1", [], files()),
		).toBeUndefined();
		expect(render).not.toHaveBeenCalled();
	});

	it("keys a row by the conversation only where the computer shows a picture", () => {
		expect(
			picturesKey("conversation-1", [], files({ others: [chip("notes.txt")] })),
		).toEqual(
			picturesKey("conversation-2", [], files({ others: [chip("notes.txt")] })),
		);
		expect(
			picturesKey("conversation-1", [], files({ asked: [attached] })),
		).not.toEqual(
			picturesKey("conversation-2", [], files({ asked: [attached] })),
		);
		expect(
			picturesKey("conversation-1", [], files({ asked: [attached] })),
		).not.toEqual(
			picturesKey("conversation-1", [], files({ others: [chip("chart.png")] })),
		);
	});
});
