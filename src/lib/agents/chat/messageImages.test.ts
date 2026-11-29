import { describe, expect, it } from "vitest";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import type { MessageImageV1 } from "./agentConversationTypes";
import { t } from "@/lib/i18n";
import {
	presentUserMessage,
	promptSummary,
	thumbnailBox,
	transcriptMessageImages,
} from "./messageImages";

const conversation = { provider: "claude", conversationId: "c1" };

function pasted(...pasteIds: Array<number | undefined>): MessageImageV1[] {
	return transcriptMessageImages(
		conversation,
		pasteIds.map((pasteId, index) => ({
			kind: "image",
			record: 40,
			index,
			mediaType: "image/png",
			byteSize: 8,
			...(pasteId === undefined ? {} : { pasteId }),
		})),
	);
}

describe("transcriptMessageImages", () => {
	it("names each reference in the conversation it was read from", () => {
		expect(pasted(3, undefined)).toEqual([
			{
				source: {
					kind: "provider_transcript",
					provider: "claude",
					conversationId: "c1",
					record: 40,
					index: 0,
				},
				pasteId: 3,
			},
			{
				source: {
					kind: "provider_transcript",
					provider: "claude",
					conversationId: "c1",
					record: 40,
					index: 1,
				},
			},
		]);
		expect(transcriptMessageImages(conversation)).toEqual([]);
	});
});

describe("presentUserMessage", () => {
	const text = (markdown: string, images: MessageImageV1[]) =>
		presentUserMessage(markdown, images).text;

	it("lets the image take its token's place", () => {
		const message = presentUserMessage("[Image #1] what is this?", pasted(1));
		expect(message.text).toBe("what is this?");
		expect(message.images).toEqual([
			{ ...pasted(1)[0], key: expect.any(String) },
		]);
		expect(text("[Image #1]", pasted(1))).toBe("");
		expect(text("now [Image #4]", pasted(4))).toBe("now");
	});

	it("keeps the words around several tokens one space apart", () => {
		expect(text("[Image #20] [Image #21] which one?", pasted(20, 21))).toBe(
			"which one?",
		);
		expect(
			text("not that, [Image #22] [Image #23] this phone", pasted(22, 23)),
		).toBe("not that, this phone");
	});

	it("leaves a token with no image as written", () => {
		expect(text("[Image #2] and [Image #3]", pasted(3))).toBe("[Image #2] and");
		expect(text("[Image #9] gone", [])).toBe("[Image #9] gone");
		// An image whose token is unknown still shows; the text is untouched.
		const unnumbered = presentUserMessage(
			"  spaced  [Image #1]",
			pasted(undefined),
		);
		expect(unnumbered.text).toBe("  spaced  [Image #1]");
		expect(unnumbered.images).toHaveLength(1);
	});

	it("drops only the lines the tokens leave empty", () => {
		expect(text("[Image #1]\n\n  indented\nlast  ", pasted(1))).toBe(
			"  indented\nlast  ",
		);
		expect(text("first\n[Image #1]\nlast", pasted(1))).toBe("first\nlast");
	});

	it("shows the composer's file references as images after the pasted ones", () => {
		const markdown = buildPromptWithAttachments("[Image #1] compare", [
			"/attachments/s1/1-shot.png",
		]);
		const message = presentUserMessage(markdown, pasted(1));
		expect(message.text).toBe("compare");
		expect(message.images.map(({ source }) => source.kind)).toEqual([
			"provider_transcript",
			"chat_attachment",
		]);
		expect(message.images[1]).toEqual({
			key: expect.any(String),
			source: { kind: "chat_attachment", path: "/attachments/s1/1-shot.png" },
			fileName: "1-shot.png",
		});
	});

	it("keys each image by its exact source", () => {
		const keys = (images: MessageImageV1[]) =>
			presentUserMessage("[Image #1]", images).images.map(({ key }) => key);
		const [first] = keys(pasted(1, 2));
		// The same image read again keeps its key; another record is another.
		expect(keys(pasted(1))).toEqual([first]);
		const moved = pasted(1).map((image) => ({
			...image,
			source: { ...image.source, record: 41 },
		}));
		expect(keys(moved)).not.toContain(first);
		// The same file referenced twice is still two images.
		const twice = presentUserMessage(
			buildPromptWithAttachments("", ["/a/1.png", "/a/1.png"]),
		).images;
		expect(new Set(twice.map(({ key }) => key)).size).toBe(2);
	});

	it("returns a message without images as written", () => {
		expect(presentUserMessage("  just text\n")).toEqual({
			text: "  just text\n",
			images: [],
		});
	});
});

describe("promptSummary", () => {
	it("keeps the person's words without the images they attached", () => {
		expect(promptSummary("[Image #1] the fourth bar is off")).toBe(
			"the fourth bar is off",
		);
		expect(promptSummary("not that, [Image #2] [Image #3] this phone")).toBe(
			"not that, this phone",
		);
		expect(
			promptSummary(
				buildPromptWithAttachments("compare it with the diagram", ["/a/1.png"]),
			),
		).toBe("compare it with the diagram");
	});

	it("says how many images a prompt of only images held", () => {
		expect(promptSummary("[Image #5]")).toBe(t("agents.chat.image.label"));
		expect(
			promptSummary(buildPromptWithAttachments("[Image #6]", ["/a/1.png"])),
		).toBe(t("agents.chat.image.count", { count: 2 }));
	});

	it("leaves a prompt without images as written", () => {
		expect(promptSummary("  run the tests\n")).toBe("run the tests");
		expect(promptSummary("")).toBe("");
	});
});

describe("thumbnailBox", () => {
	const size = (width: number, height: number) => ({ width, height });

	it("gives a row one height, each width clamped to 4–16rem", () => {
		expect(thumbnailBox("row", size(960, 540))).toEqual(size(228, 128));
		// A tall phone screen and a wide strip are cropped to the clamp.
		expect(thumbnailBox("row", size(390, 844))).toEqual(size(64, 128));
		expect(thumbnailBox("row", size(1600, 300))).toEqual(size(256, 128));
		// A small image is brought up to the row's height.
		expect(thumbnailBox("row", size(96, 64))).toEqual(size(192, 128));
	});

	it("keeps a single image's aspect within the caps, never enlarged", () => {
		expect(thumbnailBox("single", size(960, 540))).toEqual(size(228, 128));
		expect(thumbnailBox("single", size(390, 844))).toEqual(size(59, 128));
		expect(thumbnailBox("single", size(1600, 300))).toEqual(size(256, 48));
		expect(thumbnailBox("single", size(96, 64))).toEqual(size(96, 64));
	});

	it("holds the widest box for an image of unknown size", () => {
		expect(thumbnailBox("row")).toEqual(size(256, 128));
		expect(thumbnailBox("single")).toEqual(size(256, 128));
	});
});
