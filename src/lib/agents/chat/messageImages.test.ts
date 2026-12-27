import { describe, expect, it } from "vitest";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { cutNoticeWith } from "@/test/cutNoticeFixture";
import workMessages from "../../../../crates/dure-app/testdata/work-message-v1.json";
import type { MessageImageV1 } from "./agentConversationTypes";
import {
	presentUserMessage,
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

/** What an agent is given for a message its person sent in Work. */
const workMessage = (name: string) => {
	const found = workMessages.messages.find((entry) => entry.case === name);
	if (!found) throw new Error(`no work message: ${name}`);
	return found.prompt;
};

describe("presentUserMessage", () => {
	it("shows a message Dure gave its agent again without the words Dure wrote around it", () => {
		const sent = buildPromptWithAttachments("Compare these.", [
			"/home/ada/before.png",
			"/home/ada/notes.pdf",
		]);
		const message = presentUserMessage(cutNoticeWith(sent));
		expect(message.text).toBe("Compare these.");
		expect(message.images.map(({ path }) => path)).toEqual(["/home/ada/before.png"]);
		expect(message.files).toEqual([
			{ fileName: "notes.pdf", path: "/home/ada/notes.pdf" },
		]);
		// Words that are not Dure's, word for word, stay.
		const other = cutNoticeWith(sent).replace("here it is again", "here it is once more");
		expect(presentUserMessage(other).text).toContain("here it is once more");
	});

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
			// A file here: the viewer can show it in Finder (#3114).
			path: "/attachments/s1/1-shot.png",
		});
		expect(message.images[0].path).toBeUndefined();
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
			files: [],
		});
	});

	it("uses Windows file names for display and keeps saved paths for reading", () => {
		const shot = String.raw`\\?\C:\Users\a b\.dure\chat-attachments\s1\0-shot.png`;
		const log = String.raw`D:\drop\1-build.log`;
		const message = presentUserMessage(
			buildPromptWithAttachments("compare", [shot, log]),
		);
		expect(message.text).toBe("compare");
		expect(message.images).toMatchObject([
			{
				source: { kind: "chat_attachment", path: shot },
				fileName: "0-shot.png",
			},
		]);
		expect(message.files).toEqual([{ fileName: "1-build.log", path: log }]);
	});

	it("lists network and device paths without requesting a local thumbnail", () => {
		const paths = [
			String.raw`\\server\share\shot.png`,
			String.raw`\\?\UNC\server\share\shot.png`,
			String.raw`\\.\pipe\shot.png`,
			"//server/share/shot.png",
		];
		const message = presentUserMessage(buildPromptWithAttachments("see", paths));
		expect(message.images).toEqual([]);
		expect(message.files).toEqual(
			paths.map((path) => ({ path, fileName: "shot.png" })),
		);
	});

	it("shows attached images as thumbnails and every other attached file by name", () => {
		const message = presentUserMessage(
			buildPromptWithAttachments("This is what CI shows", [
				"/tmp/drop/0-ci.PNG",
				"/tmp/drop/1-build.log",
				"/tmp/drop/2-trace.json",
			]),
		);
		expect(message.text).toBe("This is what CI shows");
		expect(message.images.map((image) => image.fileName)).toEqual(["0-ci.PNG"]);
		expect(message.files).toEqual([
			{ fileName: "1-build.log", path: "/tmp/drop/1-build.log" },
			{ fileName: "2-trace.json", path: "/tmp/drop/2-trace.json" },
		]);
	});

	it("shows thumbnails and file names in the order attached, wherever the lines stand", () => {
		// The pictures' lines come first; a conversation from before #3634 has
		// every line in the order attached. The bubble shows both alike.
		const paths = [
			"/tmp/drop/0-build.log",
			"/tmp/drop/1-a.png",
			"/tmp/drop/2-trace.json",
			"/tmp/drop/3-b.png",
		];
		const earlier = paths.map(
			(path, index) => `Read the attached image ${index + 1} before starting: ${path}`,
		);
		for (const markdown of [
			buildPromptWithAttachments("look", paths),
			["look", "", ...earlier].join("\n"),
		]) {
			const message = presentUserMessage(markdown);
			expect(message.images.map((image) => image.fileName)).toEqual(["1-a.png", "3-b.png"]);
			expect(message.files.map((file) => file.fileName)).toEqual([
				"0-build.log",
				"2-trace.json",
			]);
		}
	});

	it("counts the images a message sent to a Host instead of reading them here, and keeps its pasted ones and other files", () => {
		const markdown = buildPromptWithAttachments("compare these", [
			"/tmp/dure-drop.a1/before.png",
			"/tmp/dure-drop.a1/after.png",
			"/tmp/dure-drop.a1/build.log",
		]);
		const message = presentUserMessage(markdown, pasted(1), "Build box");
		expect(message.text).toBe("compare these");
		expect(message.images.map(({ source }) => source.kind)).toEqual([
			"provider_transcript",
		]);
		expect(message.imagesOnHost).toEqual({ host: "Build box", count: 2 });
		expect(message.files).toEqual([
			{ fileName: "build.log", path: "/tmp/dure-drop.a1/build.log" },
		]);
		expect(
			presentUserMessage(buildPromptWithAttachments("a log", ["/tmp/x/build.log"]), [], "Build box")
				.imagesOnHost,
		).toBeUndefined();
	});

	it("shows a message sent in Work as the person wrote it, its files by name", () => {
		const message = presentUserMessage(workMessage("files sent with the words"));
		expect(message.text).toBe("The plan");
		// The app reads a thumbnail only from the composer's own folder, so a
		// picture the backend received stays a file to open.
		expect(message.images).toEqual([]);
		expect(message.files.map(({ fileName }) => fileName)).toEqual([
			"plan.png",
			"notes 1.md",
		]);
		const onHost = presentUserMessage(
			workMessage("files sent with the words"),
			[],
			"Build box",
		);
		expect(onHost.imagesOnHost).toBeUndefined();
		expect(onHost.files).toEqual(message.files);
		expect(message.replyTo).toBeUndefined();
	});

	it("preserves the quoted reply target for a Work reply message", () => {
		const reply = presentUserMessage(
			workMessage("a reply, whose quoted message is not the person's words now"),
		);
		expect(reply.text).toBe("Yes.");
		expect(reply.replyTo).toEqual({
			whose: "agent",
			words: "The release can go out tomorrow",
		});
	});
});
