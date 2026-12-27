import { describe, expect, it } from "vitest";
import {
	buildPromptWithAttachments,
	openWorkMessage,
	splitPromptAttachments,
} from "@/lib/agents/attachmentPrompt";
import { cutNoticeWith } from "@/test/cutNoticeFixture";
import { EMPTY_CHAT_DRAFT } from "./agentChatDraftStoreSlice";
import {
	draftWithInput,
	editedInputIdScope,
	editedWorkInput,
	handedOverDraftText,
	withoutWorkFile,
	workDraftFiles,
} from "./workMessageDraft";
import vectors from "../../../../crates/dure-app/testdata/work-message-v1.json";

const instructions = openWorkMessage(vectors.messages[0].prompt)!.instructions;
const joined = (current: string, input: string) => `${current}\n${input}`;
const ID = "team-mention-0123456789abcdef0123456789abcdef";
const files = (...paths: string[]) =>
	`\nFiles sent with it, on this computer:\n\n${paths.map((path) => `- ${path}\n`).join("")}`;
const sent = `${instructions}> Look at this\n>\n> and that\n${files("/in/a.png", "/in/b.txt")}`;
const open = () => draftWithInput(EMPTY_CHAT_DRAFT, sent, ID, joined)!;

describe("a Work message taken back into the Chat composer", () => {
	it("shows the person's words and files, and none of Dure's text", () => {
		const draft = open();
		expect(draft.text).toBe("Look at this\n\nand that");
		expect(workDraftFiles(draft).map(({ fileName }) => fileName)).toEqual(["a.png", "b.txt"]);
	});

	it("is sent as the edited words would have been sent from Work", () => {
		const { workMessage } = open();
		expect(editedWorkInput(workMessage!, "Only\n\nthis", ["/saved/c.png"])).toBe(
			`${instructions}> Only\n>\n> this\n${files("/in/a.png", "/in/b.txt", "/saved/c.png")}`,
		);
	});

	it("loses a file the person takes out, and the list with the last one", () => {
		const one = withoutWorkFile(open(), "/in/a.png");
		expect(editedWorkInput(one.workMessage!, "Look")).toBe(
			`${instructions}> Look\n${files("/in/b.txt")}`,
		);
		const none = withoutWorkFile(one, "/in/b.txt");
		expect(editedWorkInput(none.workMessage!, "Look")).toBe(`${instructions}> Look\n`);
	});

	it("keeps what the agent was told of a file that is not on the computer", () => {
		const missing = "c.txt: it could not be put on this computer";
		const draft = draftWithInput(EMPTY_CHAT_DRAFT, `${instructions}> Hi\n${files(missing)}`, ID, joined)!;
		expect(draft.text).toBe("Hi");
		expect(editedWorkInput(draft.workMessage!, "Hello")).toBe(`${instructions}> Hello\n${files(missing)}`);
	});

	it("takes back a message Dure queued again inside its notice of a cut turn as the message alone", () => {
		expect(
			draftWithInput(EMPTY_CHAT_DRAFT, cutNoticeWith("typed in Chat"), "chat-message-1-queued", joined),
		).toEqual({ text: "typed in Chat", attachments: [] });
		const draft = draftWithInput(EMPTY_CHAT_DRAFT, cutNoticeWith(sent), `${ID}-queued`, joined)!;
		expect(draft.text).toBe("Look at this\n\nand that");
		expect(draft.workMessage?.input).toBe(sent);
	});

	it("never mixes with other writing", () => {
		expect(draftWithInput({ text: "mine", attachments: [] }, sent, ID, joined)).toBeUndefined();
		expect(draftWithInput(open(), "typed in Chat", "chat-message-1", joined)).toBeUndefined();
	});

	it("joins a message typed in Chat to the draft as it is", () => {
		expect(draftWithInput({ text: "mine", attachments: [] }, "typed", "chat-message-1", joined)).toEqual({
			text: "mine\ntyped",
			attachments: [],
		});
	});

	it("writes the files of two messages joined into one draft as a send writes them", () => {
		const first = buildPromptWithAttachments("look", ["/in/a.png", "/in/b.log"]);
		const second = buildPromptWithAttachments("", ["/in/c.png"]);
		// Joined as they were, a picture's line would follow the log's, and a
		// reader that knows one word would take that line alone.
		expect(draftWithInput({ text: first, attachments: [] }, second, "chat-message-2", joined)?.text).toBe(
			"look\n\n" +
				"Read the attached image 1 before starting: /in/a.png\n" +
				"Read the attached image 2 before starting: /in/c.png\n" +
				"Read the attached file 3 before starting: /in/b.log",
		);
	});

	it("keeps the words above the files as typed, and files that already stand as a send writes them", () => {
		const typed = "    def f():\n        pass";
		// Pictures first already: the join is left as it is.
		const queued = buildPromptWithAttachments("see", ["/in/a.png", "/in/b.log"]);
		expect(draftWithInput({ text: typed, attachments: [] }, queued, "chat-message-2", joined)?.text).toBe(
			`${typed}\n${queued}`,
		);
		// A picture below the log: only the lines are written again.
		const withLog = `${typed}\n\n\nRead the attached file 1 before starting: /in/b.log`;
		const picture = buildPromptWithAttachments("", ["/in/c.png"]);
		expect(draftWithInput({ text: withLog, attachments: [] }, picture, "chat-message-2", joined)?.text).toBe(
			`${typed}\n\n\n` +
				"Read the attached image 1 before starting: /in/c.png\n" +
				"Read the attached file 2 before starting: /in/b.log",
		);
	});

	it("names the edit after the first input, also when it is edited again", () => {
		expect(editedInputIdScope(ID)).toBe(`${ID}-edited`);
		expect(editedInputIdScope(`${ID}-queued`)).toBe(`${ID}-edited`);
		expect(editedInputIdScope(`${ID}-edited-9f3b-1`)).toBe(`${ID}-edited`);
		expect(editedInputIdScope("chat-message-1")).toBeUndefined();
	});

	it("hands its words and files to another agent's composer without the instructions", () => {
		const split = splitPromptAttachments(handedOverDraftText(open()));
		expect(split.body).toBe("Look at this\n\nand that");
		expect(split.attachments.map(({ path }) => path)).toEqual(["/in/a.png", "/in/b.txt"]);
	});
});
