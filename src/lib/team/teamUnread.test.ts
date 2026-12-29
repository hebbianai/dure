import { describe, expect, it } from "vitest";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import { emptyWorkspace, withAnswer } from "@/lib/team/client/workspaceState";
import {
	needYouOnly,
	nextCountChange,
	sameTeamUnread,
	teamUnreadCount,
	unreadForPerson,
} from "@/lib/team/teamUnread";
import { conversationKey, type TeamListedConversation } from "@/lib/team/teamModel";

type Listed = Omit<TeamListedConversation, "granted" | "key">;

const dm = (
	unread: number,
	mentions = 0,
	extra: Partial<Listed> = {},
): Listed => ({
	conversation: {
		id: "dm",
		kind: "dm",
		visibility: "private",
		parties: ["mina", "ray"],
		lastSeq: 9,
	},
	lastReadSeq: 9 - unread,
	unread,
	mentions,
	...extra,
});
const channel = (
	unread: number,
	mentions: number,
	extra: Partial<Listed> = {},
): Listed => ({
	conversation: {
		id: "design",
		kind: "channel",
		visibility: "open",
		name: "design",
		lastSeq: 9,
	},
	lastReadSeq: 9 - unread,
	unread,
	mentions,
	...extra,
});

describe("unreadForPerson", () => {
	it("counts every unread direct message, and only the unread messages that name the person in a channel", () => {
		expect(unreadForPerson(dm(3), 0)).toBe(3);
		expect(unreadForPerson(channel(7, 2), 0)).toBe(2);
		expect(unreadForPerson(channel(7, 0), 0)).toBe(0);
	});

	it("follows what the person chose, as alerts do", () => {
		expect(
			unreadForPerson(dm(3, 1, { notifications: { level: "mentions" } }), 0),
		).toBe(1);
		expect(
			unreadForPerson(dm(3, 1, { notifications: { level: "none" } }), 0),
		).toBe(0);
		expect(
			unreadForPerson(
				channel(7, 2, { notifications: { level: "all", mutedUntilMs: 10 } }),
				5,
			),
		).toBe(0);
		expect(
			unreadForPerson(
				channel(7, 2, { notifications: { level: "all", mutedUntilMs: 10 } }),
				10,
			),
		).toBe(2);
	});
});

describe("teamUnreadCount", () => {
	it("adds up every joined workspace", () => {
		const studio = withAnswer(
			emptyWorkspace({ id: "studio", principal: "mina" }),
			{ answer: "conversations", items: [dm(3), channel(7, 2)] },
			{ read: "conversations", replace: true },
		);
		const home = withAnswer(
			emptyWorkspace({ id: "home", principal: "mina" }),
			{ answer: "conversations", items: [channel(1, 1)] },
			{ read: "conversations", replace: true },
		);
		const state: TeamClientState = {
			workspaces: new Map([
				["studio", studio],
				["home", home],
			]),
			read: true,
		};
		expect(teamUnreadCount(state, 0)).toEqual({ channels: 6, agents: 0, unreadFrom: [] });
		expect(teamUnreadCount({ workspaces: new Map(), read: false }, 0)).toEqual({
			channels: 0,
			agents: 0,
			unreadFrom: [],
		});
	});

	it("counts what the person's agents told them in their personal workspace for Work, and ignores retired personal channels", () => {
		const personal = withAnswer(
			emptyWorkspace({ id: "mine", principal: "mina", personal: true }),
			{ answer: "conversations", items: [dm(3), channel(7, 2)] },
			{ read: "conversations", replace: true },
		);
		const studio = withAnswer(
			emptyWorkspace({ id: "studio", principal: "mina" }),
			{ answer: "conversations", items: [dm(1)] },
			{ read: "conversations", replace: true },
		);
		const state: TeamClientState = {
			workspaces: new Map([
				["mine", personal],
				["studio", studio],
			]),
			read: true,
		};
		expect(teamUnreadCount(state, 0)).toEqual({
			channels: 1, agents: 3, unreadFrom: [],
			personal: new Map([[conversationKey("mine", "dm"), { unread: 3, lastSeq: 9 }]]),
		});
	});

	it("names the agents whose words wait unread, and counts one that also waits for the person once (#2970)", () => {
		const read = (unread: number) => {
			const listed = withAnswer(
				emptyWorkspace({ id: "mine", principal: "mina", personal: true }),
				{ answer: "conversations", items: [dm(unread)] },
				{ read: "conversations", replace: true },
			);
			return withAnswer(
				listed,
				{
					answer: "people",
					people: [
						{ kind: "person", id: "mina", name: "Mina", handle: "mina", role: "owner" },
						{ kind: "agent", id: "ray", name: "ray", handle: "ray", owner: "mina", agentId: "agent-ray" },
					],
				},
				{ read: "people" },
			);
		};
		const counted = teamUnreadCount({ workspaces: new Map([["mine", read(1)]]), read: true }, 0);
		expect(counted).toEqual({
			channels: 0, agents: 1, unreadFrom: ["agent-ray"],
			personal: new Map([[conversationKey("mine", "dm"), { unread: 1, lastSeq: 9, agentId: "agent-ray" }]]),
		});
		expect(needYouOnly(["agent-ray", "agent-theo"], counted)).toBe(1);
		const none = teamUnreadCount({ workspaces: new Map([["mine", read(0)]]), read: true }, 0);
		expect(none.unreadFrom).toEqual([]);
		expect(needYouOnly(["agent-ray", "agent-theo"], none)).toBe(2);
	});
});

describe("needYouOnly", () => {
	it("counts an agent of whom nobody knows whether it has the person's message once, with those that need them (#4301)", () => {
		const unread = { channels: 0, agents: 2, unreadFrom: ["told"], unconfirmedFrom: ["both", "lost", "told"] };
		// "both" needs the person too; the words of "told" wait unread, and it counts there.
		expect(needYouOnly(["asks", "both"], unread)).toBe(3);
		expect(needYouOnly([], unread)).toBe(2);
		// An id the needs name twice counts twice, as it did.
		expect(needYouOnly(["dup", "dup", "both"], unread)).toBe(4);
		expect(sameTeamUnread(unread, { ...unread, unconfirmedFrom: ["both", "lost", "told"] })).toBe(true);
		expect(sameTeamUnread(unread, { ...unread, unconfirmedFrom: ["lost"] })).toBe(false);
		expect(sameTeamUnread(unread, { channels: 0, agents: 2, unreadFrom: ["told"] })).toBe(false);
	});
});

describe("nextCountChange", () => {
	it("is the soonest end of a mute still running", () => {
		const muted = (until: number, id: string) =>
			channel(1, 1, {
				conversation: {
					id,
					kind: "channel",
					visibility: "open",
					name: id,
					lastSeq: 9,
				},
				notifications: { level: "all", mutedUntilMs: until },
			});
		const state: TeamClientState = {
			workspaces: new Map([
				[
					"mine",
					withAnswer(
						emptyWorkspace({ id: "mine", principal: "mina", personal: true }),
						{ answer: "conversations", items: [muted(15, "retired-personal")] },
						{ read: "conversations", replace: true },
					),
				],
				[
					"studio",
					withAnswer(
						emptyWorkspace({ id: "studio", principal: "mina" }),
						{
							answer: "conversations",
							items: [muted(50, "a"), muted(30, "b"), muted(5, "c"), dm(1)],
						},
						{ read: "conversations", replace: true },
					),
				],
			]),
			read: true,
		};
		expect(nextCountChange(state, 10)).toBe(30);
		expect(nextCountChange(state, 60)).toBeUndefined();
	});
});
