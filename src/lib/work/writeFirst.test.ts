import { describe, expect, it, vi } from "vitest";
import type { TeamCommand } from "@/lib/team/client/contract";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { conversationKey } from "@/lib/team/teamModel";
import { writeFirst } from "@/lib/work/writeFirst";

type List = Pick<DirectConversations, "openWith" | "workspaceOf">;

/** A backend whose open and post answer as given, and what was posted. */
function backend({
	open = async () => ({ conversation: "dm-new", principal: "prn-agy" }),
	post = async () => ({ answer: "posted", with: { seq: 1 } }),
}: {
	open?: List["openWith"];
	post?: (command: TeamCommand) => Promise<unknown>;
} = {}) {
	const command = vi.fn(async (_organization: string, sent: TeamCommand) => post(sent));
	const list = {
		openWith: vi.fn(open),
		workspaceOf: vi.fn(() => ({ organization: "org-mine", client: { command } })),
	} as unknown as List;
	return { list, command };
}

describe("the person's first words to an agent (#3111)", () => {
	it("opens their conversation on the agent's backend by its id there, then posts the words in it", async () => {
		const { list, command } = backend();
		const outcome = await writeFirst(list, { profile: "local", agentId: "agent-agy" }, "Hello", "c-1");
		expect(list.openWith).toHaveBeenCalledWith("local", "agent-agy");
		expect(command).toHaveBeenCalledExactlyOnceWith("org-mine", {
			do: "post",
			conversation: "dm-new",
			body: "Hello",
			mentions: [],
			clientId: "c-1",
		});
		expect(outcome).toEqual({ taken: true, conversation: conversationKey("org-mine", "dm-new") });
	});

	it("says why when the backend opens nothing, and posts nothing", async () => {
		const update = { reason: "hosting.server_update" };
		const { list, command } = backend({ open: async () => ({ refused: update }) });
		expect(await writeFirst(list, { profile: "server-1", agentId: "agent-agy" }, "Hello")).toEqual({
			taken: false,
			notice: update,
		});
		expect(command).not.toHaveBeenCalled();
		const unreached = backend({ open: () => Promise.reject(new Error("gone")) });
		expect(await writeFirst(unreached.list, { profile: "local", agentId: "agent-agy" }, "Hello")).toEqual({
			taken: false,
			notice: { reason: "unavailable" },
		});
	});

	it("names the conversation it opened when the post there is refused, or gets no answer", async () => {
		const here = conversationKey("org-mine", "dm-new");
		const refused = backend({ post: async () => ({ refused: { reason: "not_sent" } }) });
		expect(await writeFirst(refused.list, { profile: "local", agentId: "agent-agy" }, "Hello")).toEqual({
			taken: false,
			notice: { reason: "not_sent" },
			conversation: here,
		});
		const lost = backend({ post: () => Promise.reject(new Error("gone")) });
		expect(await writeFirst(lost.list, { profile: "local", agentId: "agent-agy" }, "Hello")).toEqual({
			taken: false,
			notice: { reason: "unavailable" },
			conversation: here,
		});
	});
});
