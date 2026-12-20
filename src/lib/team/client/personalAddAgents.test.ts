import { describe, expect, it, vi } from "vitest";
import { channelsActions } from "@/lib/team/client/channelsSource";
import type { TeamCommand, TeamRefused, TeamReply } from "@/lib/team/client/contract";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { PageVisibility } from "@/lib/team/client/readMarks";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";

const VISIBLE: PageVisibility = { visible: () => true, onChange: () => () => {} };

function organization(personal: boolean): FakeOrganization {
	return {
		workspace: { id: "org-mine", name: "Mine", principal: "prn-me", ...(personal ? { personal } : {}) },
		granted: ["organization.read", "conversation.create"],
		people: [{ kind: "person", id: "prn-me", name: "You", handle: "you" }],
		conversations: [
			{
				conversation: { id: "ops", kind: "channel", visibility: "open", name: "ops", lastSeq: 0 },
				members: ["prn-me"],
				messages: [],
				lastReadSeq: 0,
				granted: ["conversation.read", "message.post"],
			},
		],
		unsent: [],
	};
}

/** A host that brings this backend's agents in as its personal workspace's
 * does, refusing the one named in `refuses`. */
async function workspace({ personal = true, refuses }: { personal?: boolean; refuses?: string } = {}) {
	const host = createFakeTeamHost([organization(personal)]);
	const sent: TeamCommand[] = [];
	const passOn = host.client.command.bind(host.client);
	host.client.command = vi.fn(async (organization: string, command: TeamCommand): Promise<TeamReply | TeamRefused> => {
		if (command.do === "register_agent") {
			sent.push(command);
			return command.agent === refuses
				? { refused: { reason: "home.unknown_agent" } }
				: { reply: "agent", principal: `prn-${command.agent}` };
		}
		if (command.do === "seat_agent") {
			sent.push(command);
			return { reply: "done" };
		}
		return passOn(organization, command);
	});
	const people = vi.spyOn(host.client, "query");
	const store = createTeamClientStore(host.client, { visibility: VISIBLE });
	await store.start();
	return { actions: channelsActions(store), sent, people };
}

const OPS = conversationKey("org-mine", "ops");

describe("adding this computer's agents to a channel of the personal workspace", () => {
	it("brings each into the workspace, then into the channel, in the order chosen", async () => {
		const { actions, sent, people } = await workspace();
		people.mockClear();
		expect(await actions.addAgents?.(OPS, ["ag-lead", "ag-docs"])).toEqual({ taken: true });
		expect(sent).toEqual([
			{ do: "register_agent", agent: "ag-lead", managers: [] },
			{ do: "seat_agent", conversation: "ops", agent: "prn-ag-lead", withManagers: false },
			{ do: "register_agent", agent: "ag-docs", managers: [] },
			{ do: "seat_agent", conversation: "ops", agent: "prn-ag-docs", withManagers: false },
		]);
		// Who they are, by name, is read again.
		await vi.waitFor(() => expect(people).toHaveBeenCalledWith("org-mine", { read: "people" }));
	});

	it("stops at the first it could not bring in, and says why", async () => {
		const { actions, sent } = await workspace({ refuses: "ag-gone" });
		expect(await actions.addAgents?.(OPS, ["ag-lead", "ag-gone", "ag-docs"])).toEqual({
			taken: false,
			notice: { reason: "home.unknown_agent" },
		});
		expect(sent.map((command) => [command.do, "agent" in command ? command.agent : undefined])).toEqual([
			["register_agent", "ag-lead"],
			["seat_agent", "prn-ag-lead"],
			["register_agent", "ag-gone"],
		]);
	});

	it("is refused in a team workspace, where nobody's agents come in this way", async () => {
		const { actions, sent } = await workspace({ personal: false });
		expect(await actions.addAgents?.(OPS, ["ag-lead"])).toEqual({ taken: false, notice: { reason: "unsupported" } });
		expect(sent).toEqual([]);
	});
});
