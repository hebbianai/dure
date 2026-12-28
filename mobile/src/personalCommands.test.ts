import { beforeEach, describe, expect, it, vi } from "vitest";
import { readHostAnswer, readHostReply } from "@/lib/team/client/contract";
import { MESSAGES_REPLACE, messageFeatures } from "@/lib/team/client/messageFeatures";
import vector from "../../crates/dure-hub-protocol/testdata/personal-v1.json";
import { type PersonalCommand, type PersonalQuery, personalCommands, readPersonal } from "./personalCommands";

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("./invokeCommand", () => ({ invoke: native.invoke }));

const answer = (document: { answer?: unknown }) => readHostAnswer(document.answer, () => "agent");

describe("personalCommands", () => {
	beforeEach(() => native.invoke.mockReset().mockResolvedValue({ failed: "unavailable" }));

	/** The forms a computer takes, by the table its own tests read. */
	it("asks and answers in the forms a computer takes", async () => {
		const query: PersonalQuery = { read: "recent", kinds: ["dm"], limit: 50 };
		expect(vector.queries).toContainEqual(query);
		await personalCommands.hubPersonalQuery("hub-1", query);
		expect(native.invoke).toHaveBeenLastCalledWith("hub_personal_query", {
			id: "hub-1",
			input: { boxId: vector.requests[0].box_id, query },
		});

		const search: PersonalQuery = { read: "search", text: "pool timeout", kinds: ["dm"], limit: 50 };
		expect(vector.queries).toContainEqual(search);

		const naming: PersonalQuery = { read: "timeline", conversation: "cnv-0b", range: "latest", limit: 50, ...messageFeatures([MESSAGES_REPLACE]) };
		expect(naming.reads).toHaveLength(1);
		expect(vector.queries).toContainEqual(naming);

		const command: PersonalCommand = {
			do: "post",
			conversation: "cnv-0b",
			body: "B, please.",
			clientId: "c-ans-2",
			readThrough: 9,
		};
		expect(vector.commands).toContainEqual(command);
		await personalCommands.hubPersonalCommand("hub-1", command);
		expect(native.invoke).toHaveBeenLastCalledWith("hub_personal_command", {
			id: "hub-1",
			input: { boxId: vector.requests[1].box_id, command },
		});
	});

	/** What the conversation's card and targeted replies send (`talkQuestion.ts`, `talkView.ts`). */
	it("answers a question or replies to a message in the forms a computer takes", () => {
		const answers: PersonalCommand[] = [
			{ do: "post", conversation: "cnv-0b", body: "", clientId: "c-ans-4", answers: { seq: 7, value: { kind: "select", optionIds: ["o2"] } } },
			{
				do: "post",
				conversation: "cnv-0b",
				body: "",
				clientId: "c-ans-5",
				answers: { seq: 7, value: { kind: "fields", values: [{ id: "branch", value: "main" }] } },
			},
			{ do: "post", conversation: "cnv-0b", body: "Yes, that one.", clientId: "c-ans-6", answers: { seq: 7 } },
		];
		for (const command of answers) expect(vector.commands).toContainEqual(command);
		expect(vector.catalog.personal).toEqual({ version: 1, answers: true, messagesReplaceV1: true, searchV1: true });
	});

	it("reads the computer's document, its refusal, and why there is none", () => {
		const page = { answer: "recent", with: { organizationId: "org-1", items: [] } };
		expect(readPersonal({ result: { schemaVersion: 1, answer: page } }, answer)).toEqual({
			answer: "recent",
			items: [],
		});
		expect(readPersonal({ result: "later" }, answer)).toEqual({ refused: { reason: "unreadable" } });
		expect(readPersonal({ failed: "unavailable" }, (doc) => readHostReply(doc.reply))).toEqual({
			refused: { reason: "computer.unavailable" },
		});
	});
});
