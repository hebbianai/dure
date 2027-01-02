import { describe, expect, it } from "vitest";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { conversationKey } from "@/lib/team/teamModel";
import { rowQuestions, workConversationList } from "@/lib/work/conversationList";
import { teammateQuestionsByRow, unreadAsCounted } from "@/lib/work/unreadAsCounted";
import { noChoices, rowChoices } from "@/lib/work/workSections";

describe("unreadAsCounted", () => {
	const direct = (agentId: string, more: Partial<DirectConversation> & { profile?: string } = {}): DirectConversation => {
		const { profile = "local", ...rest } = more;
		return {
			conversation: `dm-${agentId}`,
			kind: "dm",
			with: [
				{ principal: "p-person", kind: "person" },
				{ principal: `p-${agentId}`, kind: "agent", agentId },
			],
			newest: { seq: 1, atMs: 1, author: `p-${agentId}`, text: "hello", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			key: `${profile} dm-${agentId}`,
			source: { profile },
			notSent: false,
			...rest,
		};
	};
	const waiting = (directs: readonly DirectConversation[]) =>
		workConversationList([], directs)
			.rows.filter((each) => each.waits)
			.map((each) => each.key);

	it("marks words that came while the list rested, the row's own count kept", () => {
		const counted = unreadAsCounted([direct("lead"), direct("ray", { unread: 3 })], ["lead", "ray"]);
		expect(counted.map((each) => each.unread)).toEqual([1, 3]);
		expect(waiting(counted)).toEqual(["local\nlead", "local\nray"]);
	});

	it("takes the mark off words read elsewhere while the list rested", () => {
		const counted = unreadAsCounted([direct("lead", { unread: 2 })], []);
		expect(counted[0].unread).toBe(0);
		expect(waiting(counted)).toEqual([]);
	});

	it("leaves a server's conversations as the list last read them", () => {
		const server = direct("lead", { profile: "build", source: { profile: "build", server: "Build server" }, unread: 2 });
		const quiet = direct("ray", { profile: "build", source: { profile: "build", server: "Build server" } });
		const counted = unreadAsCounted([server, quiet], ["ray"]);
		expect(counted[0]).toBe(server);
		expect(counted[1]).toBe(quiet);
	});

	it("keeps the mark of a question still open", () => {
		const counted = unreadAsCounted([direct("lead", { unread: 1, asking: 1 })], []);
		expect(counted[0]).toMatchObject({ unread: 0, asking: 1 });
		expect(waiting(counted)).toEqual(["local\nlead"]);
	});

	it("surfaces a teammate's questions on the local row only, leaving the agent's own questions alone", () => {
		const local = direct("lead");
		const remote = direct("lead", { profile: "server" });
		const questions = teammateQuestionsByRow(new Map([[conversationKey("workspace", "room"), "lead"]]));
		const list = workConversationList([], [remote, local], undefined, undefined, undefined, undefined, questions);
		expect(list.rows.map((row) => [row.key, row.waits, rowQuestions(row)])).toEqual([
			["local\nlead", true, 1], ["server\nlead", false, 0],
		]);
		expect(rowChoices(list.rows[0], noChoices).canHide).toBe(false);
		expect(local.asking).toBeUndefined();
		expect(local.unread).toBe(0);
	});

	it("orders the rows it marks as the list orders those that wait", () => {
		const older = direct("lead", { newest: { seq: 1, atMs: 1, author: "p-lead", text: "a", files: 0 } });
		const newer = direct("ray", { newest: { seq: 1, atMs: 2, author: "p-ray", text: "b", files: 0 } });
		expect(workConversationList([], unreadAsCounted([newer, older], ["lead"])).rows.map((each) => each.key)).toEqual([
			"local\nlead",
			"local\nray",
		]);
	});
});
