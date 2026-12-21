// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { WorkConversationSource } from "@/components/work/WorkDirectConversation";
import type { PersonalCalls } from "@/lib/team/client/personalTeamClient";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import { createDirectConversations, type DirectConversations } from "@/lib/team/direct/directConversations";
import { conversationKey } from "@/lib/team/teamModel";

const held = vi.hoisted(() => ({ list: undefined as unknown }));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({ directConversations: () => held.list }));
vi.mock("@/components/work/WorkDetail", () => ({ WorkDetailColumn: () => null }));

const NOT_ALLOWED = { code: "team_not_allowed" };
const said = (seq: number, author: string) => ({
	id: `m-${seq}`,
	conversation: "cnv-web",
	seq,
	author,
	body: "Deployed.",
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: 1_000 + seq,
	replies: 0,
});

/** A server's workspace as `hub_personal` lets a window ask it: its
 * conversations with agents and the messages of one, nothing else. */
function server() {
	const asked: string[] = [];
	const calls: PersonalCalls & FileCalls = {
		query: async (query) => {
			const { read } = query as { read: string };
			asked.push(read);
			if (read === "recent")
				return {
					answer: {
						answer: "recent",
						with: {
							items: [
								{
									conversation: "cnv-web",
									kind: "dm",
									with: [{ principal: "prn-web", kind: "agent", agentId: "agent-web", name: "web-lead" }],
									newest: { seq: 1, atMs: 1_001, author: "prn-web", text: "Deployed.", files: 0 },
									unread: 1,
									lastReadSeq: 0,
								},
							],
						},
					},
				};
			if (read === "timeline") return { answer: { answer: "messages", with: { messages: [said(1, "prn-web")], more: false } } };
			throw NOT_ALLOWED;
		},
		command: async () => ({ reply: { reply: "done" } }),
		upload: async () => ({ upload: "0f1e" }),
		file: async () => ({ refused: { refused: "denied" } }),
		watch: (from) =>
			from === undefined
				? Promise.resolve({ answer: { answer: "watched", with: { gap: true, events: [], cursor: "k1" } } })
				: new Promise(() => {}),
	};
	return { asked, calls };
}

function Listed() {
	const source = useOptionalTeamChannels();
	const actions = source?.actions;
	if (!source) return <output>no source</output>;
	const key = conversationKey("org-server", "cnv-web");
	const listed = source.snapshot.conversations.get("org-server")?.some((each) => each.key === key);
	void actions;
	return <output>{listed ? `listed, ${source.snapshot.messages.get(key)?.length ?? 0} messages` : "not listed"}</output>;
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("a conversation with an agent on a server", () => {
	it("is listed for the conversation's view", async () => {
		const there = server();
		const list: DirectConversations = createDirectConversations({
			status: async () => ({ says: "open", workspace: { organization: "org-server", person: "prn-me" }, files: false }),
			calls: () => there.calls,
			openWith: async () => ({ refused: { reason: "unsupported" } }),
			kept: () => ({ list: () => [], put: () => {}, drop: () => {}, onChange: () => () => {} }),
			onKept: () => () => {},
			personName: "You",
			shown: () => {},
			visibility: { visible: () => true, onChange: () => () => {} },
		});
		held.list = list;
		list.setSources([{ profile: "server-1", server: "Build server" }]);
		const stop = list.watch();
		await act(() => vi.advanceTimersByTimeAsync(2_000));
		expect(list.getState().rows.map((row) => row.conversation)).toEqual(["cnv-web"]);
		render(
			<WorkConversationSource profile="server-1">
				<Listed />
			</WorkConversationSource>,
		);
		await act(() => vi.advanceTimersByTimeAsync(30_000));
		console.log("asked:", [...new Set(there.asked)].join(", "), "| view:", screen.getByRole("status").textContent);
		expect(screen.getByRole("status").textContent).toBe("listed, 0 messages");
		stop();
	});
});
