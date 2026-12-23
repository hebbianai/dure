import { describe, expect, it } from "vitest";
import {
	openWorkMessage,
	splitPromptAttachments,
} from "@/lib/agents/attachmentPrompt";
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
