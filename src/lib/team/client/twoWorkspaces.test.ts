import { describe, expect, it, vi } from "vitest";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { PageVisibility } from "@/lib/team/client/readMarks";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey, conversationOf, type TeamMessage } from "@/lib/team/teamModel";

const VISIBLE: PageVisibility = { visible: () => true, onChange: () => () => {} };
const GRANTED = ["conversation.read", "message.post", "thread.reply", "reaction.add"];

/** A workspace whose host gives its channel, its messages and its people
 * the same ids as any other made here. */
function workspace(id: string, word: string): FakeOrganization {
	const message = (seq: number, extra: Partial<TeamMessage> = {}): TeamMessage => ({
		id: `msg-${seq}`,
		conversation: "general",
		seq,
		author: "prn-me",
		body: `${word} ${seq}`,
		mentions: [],
		clientId: `c-${seq}`,
		createdAtMs: seq,
		replies: 0,
		...extra,
	});
	return {
		workspace: { id, name: word, principal: "prn-me" },
		granted: ["organization.read"],
		people: [
			{ kind: "person", id: "prn-me", name: `Me at ${word}`, handle: "me" },
			{ kind: "person", id: "prn-ray", name: `Ray at ${word}`, handle: "ray" },
		],
		conversations: [
			{
				conversation: { id: "general", kind: "channel", visibility: "open", name: word, lastSeq: 3 },
				members: ["prn-me", "prn-ray"],
				messages: [message(1, { replies: 1 }), message(2, { threadRoot: 1 }), message(3, { author: "prn-ray" })],
				lastReadSeq: 0,
				granted: GRANTED,
			},
		],
		unsent: [{ change: "post", conversation: "general", message: `kept-${word}`, body: `kept at ${word}` }],
	};
}

async function both() {
	const host = createFakeTeamHost([workspace("org-harbor", "harbor"), workspace("org-cove", "cove")]);
	const commands = vi.spyOn(host.client, "command");
	const tryAgain = vi.spyOn(host.client, "tryAgain");
	const takeDown = vi.spyOn(host.client, "takeDown");
	const store = createTeamClientStore(host.client, { visibility: VISIBLE });
	await store.start();
	const harbor = conversationKey("org-harbor", "general");
	const cove = conversationKey("org-cove", "general");
	const actions = channelsActions(store);
	for (const [organization, root] of [["org-harbor", 1], ["org-cove", 1]] as const) {
		await store.show(organization, "general");
		await store.show(organization, "general", root);
	}
	return { store, actions, commands, tryAgain, takeDown, harbor, cove };
}

describe("a conversation is found by its workspace and its id", () => {
	it("names one by both, and gives both back", () => {
		const key = conversationKey("org-harbor", "general");
		expect(key).not.toBe(conversationKey("org-cove", "general"));
		expect(conversationOf(key)).toEqual({ organization: "org-harbor", conversation: "general" });
		// No id runs into the other, whatever is in it.
		expect(conversationKey("a", "b\u0000c")).not.toBe(conversationKey("a\u0000b", "c"));
		expect(conversationKey('a","b', "c")).not.toBe(conversationKey("a", 'b","c'));
	});

	it("shows each workspace's own messages, members, kept changes and people", async () => {
		const { store, harbor, cove } = await both();
		for (const [organization, key, word] of [["org-harbor", harbor, "harbor"], ["org-cove", cove, "cove"]] as const) {
			const shown = channelsSnapshot(store.getState(), organization);
			expect(shown.conversations.get(organization)?.map((listed) => [listed.key, listed.conversation.name])).toEqual([
				[key, word],
			]);
			expect(shown.messages.get(key)?.map((message) => message.body)).toEqual([`${word} 1`, `${word} 2`, `${word} 3`]);
			expect(shown.unsent?.get(key)?.map((kept) => kept.body)).toEqual([`kept at ${word}`]);
			expect(shown.members.get(key)).toEqual(["prn-me", "prn-ray"]);
			expect(shown.directory.get("prn-ray")?.name).toBe(`Ray at ${word}`);
		}
	});

	it("sends every request to the workspace it was made in", async () => {
		const { store, actions, commands, tryAgain, takeDown, harbor, cove } = await both();
		for (const [organization, key, word] of [["org-harbor", harbor, "harbor"], ["org-cove", cove, "cove"]] as const) {
			commands.mockClear();
			await actions.post(key, { body: `to ${word}`, mentions: [], files: [] });
			await actions.post(key, { body: `reply to ${word}`, mentions: [], files: [] }, 1);
			await actions.edit(key, 1, `changed at ${word}`);
			await actions.react(key, 3, "👍", true);
			await actions.remove(key, 1);
			expect(commands.mock.calls.map(([to, command]) => [to, command.do])).toEqual(
				["post", "post", "edit", "react", "delete"].map((what) => [organization, what]),
			);
			await actions.takeDown(key, 3);
			expect(takeDown).toHaveBeenLastCalledWith(organization, expect.objectContaining({ conversation: "general", seq: 3 }));
			await actions.tryAgain(key, `kept-${word}`);
			expect(tryAgain).toHaveBeenLastCalledWith(organization, `kept-${word}`);
			const bodies = channelsSnapshot(store.getState(), organization).messages.get(key)?.map((message) => message.body);
			expect(bodies).toContain(`to ${word}`);
			expect(bodies).not.toContain(`to ${word === "harbor" ? "cove" : "harbor"}`);
		}
	});

	it("reads, and opens a closed composer, only where the person did", async () => {
		const { store, actions, harbor } = await both();
		const unread = (organization: string) =>
			channelsSnapshot(store.getState(), organization).conversations.get(organization)?.[0].unread;
		expect([unread("org-harbor"), unread("org-cove")]).toEqual([3, 3]);
		await actions.markRead(harbor, 3);
		await vi.waitFor(() => expect(unread("org-harbor")).toBe(0));
		expect(unread("org-cove")).toBe(3);
		const anyway = vi.spyOn(store, "writeAnyway");
		channelsActions(store).writeAnyway(harbor);
		expect(anyway).toHaveBeenCalledWith("org-harbor", "general");
	});

	it("refuses a conversation its workspace no longer lists, though another lists that id", async () => {
		const { actions, commands } = await both();
		commands.mockClear();
		const outcome = await actions.post(conversationKey("org-gone", "general"), { body: "x", mentions: [], files: [] });
		expect(outcome).toEqual({ taken: false, notice: { reason: "unknown_conversation" } });
		expect(commands).not.toHaveBeenCalled();
	});
});
