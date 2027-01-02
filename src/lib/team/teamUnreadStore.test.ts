import { afterEach, describe, expect, it, vi } from "vitest";
import { forgetAgentChannel, rememberAgentChannel } from "@/lib/team/agentChannels";
import type {
	TeamClientState,
	TeamClientStore,
} from "@/lib/team/client/teamClientStore";
import { emptyWorkspace, withAnswer } from "@/lib/team/client/workspaceState";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { conversationKey } from "@/lib/team/teamModel";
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
	useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
	vi.useRealTimers();
});

describe("publishTeamUnread", () => {
	it("moves mentions between Channels and Work as the owner links or unlinks an agent", async () => {
		const held = withAnswer(
			emptyWorkspace({ id: "studio", principal: "mina", manages: true, founded: true }),
			{ answer: "conversations", items: [{
				conversation: { id: "room", kind: "channel", name: "design", visibility: "private", lastSeq: 2 },
				unread: 2, mentions: 1, lastReadSeq: 0,
			}] },
			{ read: "conversations", replace: true },
		);
		const pair = withAnswer(held, { answer: "people", people: [
			{ kind: "person", role: "owner", id: "mina", name: "Mina", handle: "mina" },
			{ kind: "person", role: "member", id: "ray", name: "Ray", handle: "ray" },
		] }, { read: "people" });
		const { store } = storeHolding({ workspaces: new Map([["studio", pair]]), read: true });
		let rows: DirectConversationsState["rows"] = [];
		let update: () => void = () => {};
		const stop = publishTeamUnread(store, {
			getState: () => ({ rows, sources: [], unread: 0, asking: 0, more: false }),
			subscribe(listener) {
				update = listener;
				return () => {};
			},
		});
		try {
			expect(useTeamUnread.getState()).toMatchObject({ channels: 1, agents: 0 });
			const link = { organization: "studio", conversation: "room", agentName: "design", agentId: "a" };
			await rememberAgentChannel(link);
			expect(useTeamUnread.getState()).toMatchObject({ channels: 0, agents: 1, unreadFrom: ["a"] });
			// A server can have a different agent with the same id.
			const removed = (profile: string): DirectConversationsState["rows"][number] => ({
				key: `${profile} dm`, conversation: "dm", kind: "dm", source: { profile },
				with: [{ principal: "bot", kind: "agent", agentId: "a", here: false }],
				unread: 0, lastReadSeq: 1, notSent: false,
				newest: { seq: 1, atMs: 1, author: "bot", text: "hello", files: 0 },
			});
			rows = [removed("server")];
			update();
			expect(useTeamUnread.getState().agents).toBe(1);
			rows = [removed("local")];
			update();
			// Both the mention and the unmentioned question alert as before.
			// The owner can read both in Channels now that Work has no row.
			expect(useTeamUnread.getState()).toEqual({ channels: 2, agents: 0, unreadFrom: [] });
			rows = [];
			update();
			await rememberAgentChannel({ ...link, through: 2 });
			expect(useTeamUnread.getState()).toEqual({ channels: 0, agents: 0, unreadFrom: [] });
			forgetAgentChannel("studio");
			expect(useTeamUnread.getState()).toEqual({ channels: 1, agents: 0, unreadFrom: [] });
		} finally {
			stop();
			forgetAgentChannel("studio");
		}
	});

	it("publishes a move between local conversations even when the total stays the same", () => {
		const personal = (id: string, unread: number, lastSeq = 2): TeamClientState => ({
			workspaces: new Map([["here", withAnswer(
				emptyWorkspace({ id: "here", principal: "me", personal: true }),
				{ answer: "conversations", items: [{
					conversation: { id, kind: "dm", visibility: "private", lastSeq },
					unread, mentions: 0, lastReadSeq: lastSeq - unread,
				}] },
				{ read: "conversations", replace: true },
			)]]),
			read: true,
		});
		const held = storeHolding(personal("first", 2));
		const stop = publishTeamUnread(held.store);
		const before = useTeamUnread.getState();
		held.set(personal("first", 2));
		expect(useTeamUnread.getState()).toBe(before);
		held.set(personal("second", 2));
		const key = conversationKey("here", "second");
		expect(useTeamUnread.getState().personal).toEqual(new Map([[key, { unread: 2, lastSeq: 2 }]]));
		held.set(personal("second", 2, 3));
		expect(useTeamUnread.getState().personal?.get(key)).toEqual({ unread: 2, lastSeq: 3 });
		held.set(personal("second", 0, 3));
		expect(useTeamUnread.getState()).toEqual(useTeamUnread.getInitialState());
		stop();
	});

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
