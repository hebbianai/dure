import { afterEach, describe, expect, it } from "vitest";
import type {
	TeamClientState,
	TeamClientStore,
} from "@/lib/team/client/teamClientStore";
import { emptyWorkspace, withAnswer } from "@/lib/team/client/workspaceState";
import { publishTeamUnread, useTeamUnread } from "@/lib/team/teamUnreadStore";

/** A team client store that holds `state` and tells its listeners. */
function storeHolding(state: TeamClientState) {
	const listeners = new Set<() => void>();
	const store = {
		getState: () => state,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};
	return {
		store: store as unknown as TeamClientStore,
		set(next: TeamClientState) {
			state = next;
			for (const listener of listeners) listener();
		},
		listeners,
	};
}

const holding = (unread: number): TeamClientState => ({
	workspaces: new Map([
		[
			"studio",
			withAnswer(
				emptyWorkspace({ id: "studio", principal: "mina" }),
				{
					answer: "conversations",
					items: [
						{
							conversation: {
								id: "dm",
								kind: "dm",
								visibility: "private",
								parties: ["mina", "ray"],
								lastSeq: 9,
							},
							lastReadSeq: 9 - unread,
							unread,
							mentions: 0,
						},
					],
				},
				{ read: "conversations", replace: true },
			),
		],
	]),
	read: true,
});

afterEach(() => useTeamUnread.setState({ count: 0 }));

describe("publishTeamUnread", () => {
	it("keeps the count on what the store holds, and leaves nothing counted once stopped", () => {
		const held = storeHolding(holding(2));
		const stop = publishTeamUnread(held.store);
		expect(useTeamUnread.getState().count).toBe(2);
		held.set(holding(5));
		expect(useTeamUnread.getState().count).toBe(5);
		stop();
		expect(useTeamUnread.getState().count).toBe(0);
		expect(held.listeners.size).toBe(0);
	});
});
