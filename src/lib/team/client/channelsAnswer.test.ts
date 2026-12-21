import { expect, it, vi } from "vitest";
import { channelsActions } from "@/lib/team/client/channelsSource";
import type { TeamCommand, TeamRefused, TeamReply } from "@/lib/team/client/contract";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";

const SEEDED: FakeOrganization = {
	workspace: { id: "org-mine", name: "Mine", principal: "prn-me", personal: true },
	granted: ["organization.read"],
	people: [{ kind: "person", id: "prn-me", name: "You", handle: "you" }],
	conversations: [
		{
			conversation: { id: "dm-1", kind: "dm", visibility: "private", parties: ["prn-me", "prn-agent"], lastSeq: 0 },
			members: ["prn-me"],
			messages: [],
			lastReadSeq: 0,
			granted: ["conversation.read", "message.post"],
		},
	],
	unsent: [],
};

it("sends an answer as one of the person's messages, with no words of its own and what was chosen", async () => {
	const host = createFakeTeamHost([SEEDED]);
	const sent: TeamCommand[] = [];
	const passOn = host.client.command.bind(host.client);
	host.client.command = vi.fn(async (organization: string, command: TeamCommand): Promise<TeamReply | TeamRefused> => {
		sent.push(command);
		return passOn(organization, command);
	});
	const store = createTeamClientStore(host.client, {
		visibility: { visible: () => true, onChange: () => () => {} },
	});
	await store.start();
	const value = { kind: "fields" as const, values: [{ id: "when", value: "Monday" }] };
	await channelsActions(store, host.client).answer(conversationKey("org-mine", "dm-1"), 3, value);
	expect(sent).toEqual([
		expect.objectContaining({ do: "post", conversation: "dm-1", body: "", mentions: [], answers: { seq: 3, value } }),
	]);
});

it("says which message a post replies to, with the person's words", async () => {
	const host = createFakeTeamHost([SEEDED]);
	const sent: TeamCommand[] = [];
	const passOn = host.client.command.bind(host.client);
	host.client.command = vi.fn(async (organization: string, command: TeamCommand): Promise<TeamReply | TeamRefused> => {
		sent.push(command);
		return passOn(organization, command);
	});
	const store = createTeamClientStore(host.client, {
		visibility: { visible: () => true, onChange: () => () => {} },
	});
	await store.start();
	const post = channelsActions(store, host.client).post;
	await post(conversationKey("org-mine", "dm-1"), { body: "Tomorrow at nine.", mentions: [], files: [], answers: 2 });
	await post(conversationKey("org-mine", "dm-1"), { body: "And another thing.", mentions: [], files: [] });
	expect(sent[0]).toMatchObject({ do: "post", body: "Tomorrow at nine.", answers: { seq: 2 } });
	expect(sent[1]).not.toHaveProperty("answers");
});
