import { describe, expect, it, vi } from "vitest";
import { createChatImages } from "./chatImagesView";
import { t } from "./i18n";
import type { ConversationImage } from "./conversationEntryWire";

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

function held(alt: string): HTMLElement {
	const box = document.createElement("div");
	box.className = "chat__image chat__image--local";
	box.setAttribute("aria-label", alt);
	return box;
}

describe("a message's picture row", () => {
	it("draws the pictures it is given first, then the ones it asks for, each in its place", async () => {
		const shown: ConversationImage = {
			record: 64,
			index: 0,
			attached: true,
			label: "before.png",
		};
		const missing: ConversationImage = {
			record: 64,
			index: 2,
			attached: true,
			label: "Picture 3",
		};
		const ask = vi.fn(async (_: string, image: ConversationImage) =>
			image.index === 0
				? ({
						outcome: "image",
						media_type: "image/png",
						data_b64: "iVBORw0KGgo=",
					} as const)
				: ({ outcome: "unavailable" } as const),
		);
		const images = createChatImages({ ask });
		const holder = images.render(
			"conversation-1",
			[shown, missing],
			[held("Picture 1")],
		);
		document.body.append(holder);
		await flush();
		await flush();
		const places = [
			...holder.querySelectorAll<HTMLElement>(".chat__images-row > *"),
		];
		expect(places.map((place) => place.className)).toEqual([
			"chat__image chat__image--local",
			"chat__image",
			"chat__file",
		]);
		expect(places[1]?.querySelector("img")?.alt).toBe("before.png");
		expect(places[2]?.textContent).toBe("Picture 3");
		expect(places[2]?.title).toBe(t("chat.image.unavailable"));
		images.dispose();
		holder.remove();
	});

	it("keeps every place as a chip when none of them can be read", () => {
		const images = createChatImages({});
		const holder = images.render(undefined, [
			{ record: 1, index: 0, attached: true, label: "spec.png" },
		]);
		expect(holder.querySelector<HTMLElement>(".chat__images-row")?.hidden).toBe(false);
		expect(
			[...holder.querySelectorAll(".chat__file")].map(
				(chip) => chip.textContent,
			),
		).toEqual(["spec.png"]);
		images.dispose();
	});
});
