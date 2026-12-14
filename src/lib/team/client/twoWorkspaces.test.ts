import { describe, expect, it, vi } from "vitest";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { PageVisibility } from "@/lib/team/client/readMarks";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey, conversationOf, type TeamMessage } from "@/lib/team/teamModel";

const VISIBLE: PageVisibility = { visible: () => true, onChange: () => () => {} };
const GRANTED = ["conversation.read", "message.post", "thread.reply", "reaction.add"];

/** A workspace whose host gives its channel and its messages' numbers the
 * same ids as any other made here, and one person another name. Who wrote
 * what, and by which client id, is each workspace's own: a change meant for
 * the other's message names the wrong one. */
function workspace(id: string, word: string): FakeOrganization {
	const [me, other] = [`prn-me-${word}`, `prn-other-${word}`];
	const message = (seq: number, extra: Partial<TeamMessage> = {}): TeamMessage => ({
		id: `msg-${seq}`,
		conversation: "general",
		seq,
		author: me,
		body: `${word} ${seq}`,
		mentions: [],
		clientId: `c-${word}-${seq}`,
		createdAtMs: seq,
		replies: 0,
		...extra,
	});
	return {
		workspace: { id, name: word, principal: me },
		granted: ["organization.read"],
		people: [
			{ kind: "person", id: me, name: `Me at ${word}`, handle: "me" },
			{ kind: "person", id: other, name: `Other at ${word}`, handle: "other" },
			{ kind: "person", id: "prn-ray", name: `Ray at ${word}`, handle: "ray" },
		],
		conversations: [
			{
				conversation: { id: "general", kind: "channel", visibility: "open", name: word, lastSeq: 3 },
				members: [me, other, "prn-ray"],
				messages: [message(1, { replies: 1 }), message(2, { threadRoot: 1 }), message(3, { author: other })],
				lastReadSeq: 0,
				granted: GRANTED,
			},
		],
		unsent: [{ change: "post", conversation: "general", message: `kept-${word}`, body: `kept at ${word}` }],
	};
}

/** Both workspaces, each with its channel and the thread in it shown. */
async function both({ shown = true } = {}) {
	const host = createFakeTeamHost([workspace("org-harbor", "harbor"), workspace("org-cove", "cove")]);
	const commands = vi.spyOn(host.client, "command");
	const queries = vi.spyOn(host.client, "query");
	const tryAgain = vi.spyOn(host.client, "tryAgain");
	const takeDown = vi.spyOn(host.client, "takeDown");
	const store = createTeamClientStore(host.client, { visibility: VISIBLE });
	await store.start();
	const harbor = conversationKey("org-harbor", "general");
	const cove = conversationKey("org-cove", "general");
	const actions = channelsActions(store);
	for (const organization of shown ? ["org-harbor", "org-cove"] : []) {
		await store.show(organization, "general");
		await store.show(organization, "general", 1);
	}
	return { store, actions, commands, queries, tryAgain, takeDown, harbor, cove };
}

/** Each workspace in turn, the second as well as the first: an id looked up
 * alone finds the first one's. */
const EACH = [["org-harbor", "harbor"], ["org-cove", "cove"]] as const;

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
			expect(shown.members.get(key)).toEqual([`prn-me-${word}`, `prn-other-${word}`, "prn-ray"]);
			expect(shown.directory.get("prn-ray")?.name).toBe(`Ray at ${word}`);
		}
	});

	it("sends every change to the workspace it was made in, naming the message there", async () => {
		const { store, actions, commands, tryAgain, takeDown, harbor, cove } = await both();
		for (const [organization, word] of EACH) {
			const key = word === "harbor" ? harbor : cove;
			const mine = { author: `prn-me-${word}`, clientId: `c-${word}-1` };
			const others = { author: `prn-other-${word}`, clientId: `c-${word}-3` };
			commands.mockClear();
			await actions.post(key, { body: `to ${word}`, mentions: [], files: [] });
			await actions.post(key, { body: `reply to ${word}`, mentions: [], files: [] }, 1);
			await actions.edit(key, 1, `changed at ${word}`);
			await actions.react(key, 3, "👍", true);
			await actions.remove(key, 1);
			expect(commands.mock.calls.map(([to, { do: what, ...command }]) => [to, what, "target" in command ? command.target : undefined])).toEqual([
				[organization, "post", undefined],
				[organization, "post", mine],
				[organization, "edit", mine],
				[organization, "react", undefined],
				[organization, "delete", mine],
			]);
			await actions.takeDown(key, 3);
			expect(takeDown).toHaveBeenLastCalledWith(organization, { conversation: "general", seq: 3, target: others });
			await actions.tryAgain(key, `kept-${word}`);
			expect(tryAgain).toHaveBeenLastCalledWith(organization, `kept-${word}`);
			const bodies = channelsSnapshot(store.getState(), organization).messages.get(key)?.map((message) => message.body);
			expect(bodies).toContain(`to ${word}`);
			expect(bodies).not.toContain(`to ${word === "harbor" ? "cove" : "harbor"}`);
		}
	});

	it("reads messages and members from the workspace they are shown for", async () => {
		const { store, actions, queries, harbor, cove } = await both({ shown: false });
		const more = vi.spyOn(store, "showMoreMembers");
		for (const [organization, word] of EACH) {
			const key = word === "harbor" ? harbor : cove;
			queries.mockClear();
			actions.show(key);
			actions.show(key, 1);
			const asked = (read: string) =>
				queries.mock.calls.flatMap(([to, query]) => (query.read === read ? [to] : []));
			await vi.waitFor(() => {
				for (const read of ["timeline", "thread", "channel_members"]) expect(asked(read), read).toEqual([organization]);
			});
			await actions.showMoreMembers(key);
			expect(more).toHaveBeenLastCalledWith(organization, "general");
		}
	});

	it("marks read, and opens a closed composer, only where the person did", async () => {
		for (const [organization, word] of EACH) {
			const { store, actions, commands, harbor, cove } = await both();
			const key = word === "harbor" ? harbor : cove;
			const elsewhere = organization === "org-harbor" ? "org-cove" : "org-harbor";
			const unread = (of: string) =>
				channelsSnapshot(store.getState(), of).conversations.get(of)?.[0].unread;
			expect([unread(organization), unread(elsewhere)]).toEqual([3, 3]);
			commands.mockClear();
			await actions.markRead(key, 3);
			await vi.waitFor(() => expect(unread(organization)).toBe(0));
			expect(unread(elsewhere)).toBe(3);
			expect(commands.mock.calls.map(([to]) => to)).toEqual([organization]);
			const anyway = vi.spyOn(store, "writeAnyway");
			channelsActions(store).writeAnyway(key);
			expect(anyway).toHaveBeenCalledExactlyOnceWith(organization, "general");
			store.stop();
		}
	});

	it("refuses a conversation its workspace no longer lists, though another lists that id", async () => {
		const { actions, commands } = await both();
		commands.mockClear();
		// The workspace is gone, or it is there and the conversation isn't.
		for (const key of [conversationKey("org-gone", "general"), conversationKey("org-cove", "gone")]) {
			const outcome = await actions.post(key, { body: "x", mentions: [], files: [] });
			expect(outcome).toEqual({ taken: false, notice: { reason: "unknown_conversation" } });
			expect(await actions.react(key, 3, "👍", true)).toEqual(outcome);
		}
		expect(commands).not.toHaveBeenCalled();
	});
});
