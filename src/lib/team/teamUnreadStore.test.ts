import { afterEach, describe, expect, it, vi } from "vitest";
import type {
	TeamClientState,
	TeamClientStore,
} from "@/lib/team/client/teamClientStore";
import { emptyWorkspace, withAnswer } from "@/lib/team/client/workspaceState";
import type { DirectConversation, DirectConversationsState } from "@/lib/team/direct/directConversations";
import { publishServerUnread, publishTeamUnread, useTeamUnread } from "@/lib/team/teamUnreadStore";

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

const holding = (unread: number, mutedUntilMs?: number): TeamClientState => ({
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
							...(mutedUntilMs === undefined
								? {}
								: { notifications: { level: "all" as const, mutedUntilMs } }),
						},
					],
				},
				{ read: "conversations", replace: true },
			),
		],
	]),
	read: true,
});

afterEach(() => {
	useTeamUnread.setState(useTeamUnread.getInitialState(), true);
	vi.useRealTimers();
});

describe("publishTeamUnread", () => {
	it("keeps the count on what the store holds, and leaves nothing counted once stopped", () => {
		const held = storeHolding(holding(2));
		const stop = publishTeamUnread(held.store);
		expect(useTeamUnread.getState().channels).toBe(2);
		held.set(holding(5));
		expect(useTeamUnread.getState().channels).toBe(5);
		stop();
		expect(useTeamUnread.getState().channels).toBe(0);
		expect(held.listeners.size).toBe(0);
	});
});

describe("publishTeamUnread when a mute ends", () => {
	it("waits for an end that is further away than one timer reaches", () => {
		vi.useFakeTimers();
		const days = 24 * 60 * 60_000;
		const held = storeHolding(holding(3, Date.now() + 30 * days));
		const counted = vi.spyOn(held.store, "getState");
		const stop = publishTeamUnread(held.store);
		vi.advanceTimersByTime(1_000);
		expect(counted).toHaveBeenCalledTimes(1);
		vi.advanceTimersByTime(30 * days - 1_001);
		expect(useTeamUnread.getState().channels).toBe(0);
		vi.advanceTimersByTime(1);
		expect(useTeamUnread.getState().channels).toBe(3);
		stop();
	});

	it("counts again at the end of the mute, with nothing else changing", () => {
		vi.useFakeTimers();
		const end = Date.now() + 60_000;
		const held = storeHolding(holding(3, end));
		const stop = publishTeamUnread(held.store);
		expect(useTeamUnread.getState().channels).toBe(0);
		vi.advanceTimersByTime(59_999);
		expect(useTeamUnread.getState().channels).toBe(0);
		vi.advanceTimersByTime(1);
		expect(useTeamUnread.getState().channels).toBe(3);
		stop();
	});
});

describe("publishServerUnread", () => {
	const directRow = (profile: string, agentId: string, unread: number): DirectConversation => ({
		conversation: `dm-${agentId}`,
		kind: "dm",
		with: [{ principal: `prn-${agentId}`, kind: "agent", agentId }],
		newest: { seq: 1, atMs: 100, author: `prn-${agentId}`, text: "hi", files: 0 },
		unread,
		lastReadSeq: unread > 0 ? 0 : 1,
		key: `${profile} dm-${agentId}`,
		source: profile === "local" ? { profile } : { profile, server: profile },
		notSent: false,
	});

	function listHolding(rows: DirectConversation[]) {
		const listeners = new Set<() => void>();
		let state: DirectConversationsState = {
			rows,
			unread: rows.reduce((all, row) => all + row.unread, 0),
			asking: 0,
			sources: [],
			more: false,
		};
		return {
			list: {
				getState: () => state,
				subscribe(listener: () => void) {
					listeners.add(listener);
					return () => listeners.delete(listener);
				},
			},
			set(next: DirectConversation[]) {
				state = {
					rows: next,
					unread: next.reduce((all, row) => all + row.unread, 0),
					asking: 0,
					sources: [],
					more: false,
				};
				for (const listener of listeners) listener();
			},
			listeners,
		};
	}

	it("publishes server unread independently of local and channel counts without double counting (#2997)", () => {
		const team = storeHolding(holding(2));
		const direct = listHolding([
			directRow("local", "loc-1", 4),
			directRow("build", "srv-1", 3),
		]);
		const stopTeam = publishTeamUnread(team.store);
		const stopServers = publishServerUnread(direct.list);
		expect(useTeamUnread.getState()).toMatchObject({
			channels: 2,
			agents: 0,
			serverAgents: 3,
			serverUnreadFrom: ["srv-1"],
		});
		// Reading the server conversation drops serverAgents back to 0 immediately.
		direct.set([directRow("local", "loc-1", 4), directRow("build", "srv-1", 0)]);
		expect(useTeamUnread.getState()).toMatchObject({
			channels: 2,
			serverAgents: 0,
			serverUnreadFrom: [],
		});
		// Stopping team publishing leaves server counts intact, and vice versa.
		direct.set([directRow("build", "srv-1", 2)]);
		stopTeam();
		expect(useTeamUnread.getState()).toMatchObject({
			channels: 0,
			serverAgents: 2,
			serverUnreadFrom: ["srv-1"],
		});
		stopServers();
		expect(useTeamUnread.getState()).toMatchObject({
			serverAgents: 0,
			serverUnreadFrom: [],
		});
		expect(direct.listeners.size).toBe(0);
	});
});
