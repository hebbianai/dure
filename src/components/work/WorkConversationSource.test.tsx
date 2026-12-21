// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { WorkConversationSource } from "@/components/work/WorkDirectConversation";
import { createFakeTeamHost } from "@/lib/team/client/fakeTeamClient";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { conversationKey, type TeamMessage } from "@/lib/team/teamModel";

const list = vi.hoisted(() => {
	const listeners = new Set<() => void>();
	let state: { rows: readonly unknown[] } = { rows: [] };
	let workspace: unknown;
	return {
		listeners,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		getState: () => state,
		workspaceOf: () => workspace,
		heardReadMark: () => {},
		set(rows: readonly unknown[], of: unknown) {
			state = { rows };
			workspace = of;
			for (const listener of listeners) listener();
		},
	};
});
vi.mock("@/lib/team/direct/appDirectConversations", () => ({ directConversations: () => list }));
vi.mock("@/components/work/WorkDetail", () => ({ WorkDetailColumn: () => null }));

afterEach(cleanup);

const message = (seq: number, author: string): TeamMessage => ({
	id: `m-${seq}`,
	conversation: "cnv-new",
	seq,
	author,
	body: "Yes, I'll take that too.",
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: seq,
	replies: 0,
	shownAs: "agent",
});

/** Shows the conversation as Work's main area does, and says who wrote its
 * messages, as the view names them. */
function Authors() {
	const source = useOptionalTeamChannels();
	const actions = source?.actions;
	useEffect(() => actions?.show(conversationKey("org-mine", "cnv-new")), [actions]);
	if (!source) return null;
	const { snapshot } = source;
	const names = [...snapshot.messages.values()].flat().map((each) => {
		const author = snapshot.directory.get(each.author);
		return author ? `${author.kind} ${author.name} @${author.handle}` : "nobody";
	});
	return <output>{names.join(", ")}</output>;
}

describe("the Work conversation's source", () => {
	it("names an agent the workspace's people were read without, by its conversation", async () => {
		// The people as they were read before the agent's conversation began:
		// the person alone.
		const host = createFakeTeamHost([
			{
				workspace: { id: "org-mine", name: "Mine", personal: true, principal: "prn-me" },
				granted: ["organization.read"],
				people: [{ kind: "person", id: "prn-me", name: "Me", handle: "me", role: "owner" }],
				conversations: [
					{
						conversation: { id: "cnv-new", kind: "dm", visibility: "private", lastSeq: 1, parties: ["prn-me", "prn-new"] },
						members: ["prn-me", "prn-new"],
						messages: [message(1, "prn-new")],
						lastReadSeq: 0,
						granted: ["message.post"],
					},
				],
			},
		]);
		const row = {
			conversation: "cnv-new",
			kind: "dm",
			with: [{ principal: "prn-new", kind: "agent", agentId: "agent-new", name: "marketing-lead", here: true }],
			newest: { seq: 1, atMs: 1, author: "prn-new", text: "Yes", files: 0 },
			unread: 1,
			lastReadSeq: 0,
			key: "local cnv-new",
			source: { profile: "local" },
			notSent: false,
		} as unknown as DirectConversation;
		const workspace = { organization: "org-mine", person: "prn-me", client: host.client };
		act(() => list.set([], workspace));
		render(
			<WorkConversationSource profile="local">
				<Authors />
			</WorkConversationSource>,
		);
		// Read with the people as they were: nobody says who wrote it.
		await waitFor(() => expect(screen.getByRole("status").textContent).toBe("nobody"));
		// The list reads the conversation, and whom it is with.
		act(() => list.set([row], workspace));
		expect(screen.getByRole("status").textContent).toBe("agent marketing-lead @marketing-lead");
	});
});
