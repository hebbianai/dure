import { describe, expect, it } from "vitest";
import {
	keptChange,
	readAgain,
	readHostAnswer,
	readNews,
	readPeople,
	readSignedAgain,
	readReplied,
	readShown,
	readTeamError,
	readUnsent,
} from "@/lib/team/client/contract";

it("reads only the failed start of its own recent conversation, even beside an unknown stage", () => {
	const row = { conversation: "dm", kind: "dm", with: [{ principal: "agent", kind: "agent", agentId: "a" }],
		newest: { seq: 1, atMs: 10, author: "me", text: "hello", files: 0 }, unread: 0, lastReadSeq: 1 };
	const start = { startFailedAtMs: 15, stage: "runtime_launch" };
	const good = { ...start, reason: "agent_runtime_workspace_unavailable" };
	const read = (items: unknown[]) => readHostAnswer({ answer: "recent", with: { items } }, () => "agent");
	for (const odd of [false, { ...start, startFailedAtMs: 0 },
		{ ...start, startFailedAtMs: 9e15 }, { ...start, startFailedAtMs: "1" }]) {
		expect(read([{ ...row, failedStart: odd }, { ...row, failedStart: good }, row])).toEqual({
			answer: "recent", items: [row, { ...row, failedStart: good }, row],
		});
	}
	const declined = { ...start, stage: "folder_not_trusted" };
	expect(read([{ ...row, failedStart: { ...declined, reason: good.reason } }])).toEqual({
		answer: "recent", items: [{ ...row, failedStart: declined }],
	});
	for (const stage of ["future", 7, undefined]) {
		expect(read([{ ...row, failedStart: { ...start, stage } }])).toEqual({
			answer: "recent", items: [{ ...row, failedStart: { ...start, stage: "other" } }],
		});
	}
	expect(read([{ ...row, failedStart: { ...start, reason: "made up /home/private --secret" } }])).toEqual({
		answer: "recent", items: [{ ...row, failedStart: start }],
	});
});

it.each([{ receipts: undefined }, { receipts: [{ seq: 1, status: "newer-state" }, { seq: 9, status: "answered" }] }])(
	"reads an old or newer personal receipt page without dropping its message: %j", ({ receipts }) => {
		const result = readHostAnswer({ answer: "messages", with: {
			messages: [{ id: "m", conversation: "c", seq: 1, author: "p", body: "My question", mentions: [], clientId: "q", createdAtMs: 1, replies: 0 }],
			more: false, ...(receipts ? { receipts } : {}),
		} }, () => "local");
		expect(result).toMatchObject({ answer: "messages", messages: [{ body: "My question" }] });
		expect(result).not.toHaveProperty("messages.0.receipt");
	});

it.each([true, false])("keeps the server's retraction status when taken is %s", (retractionTaken) => {
	const agentDelivery = { previouslyTaken: true, retractionTaken };
	const result = readHostAnswer({ answer: "messages", with: {
		messages: [{ id: "m", conversation: "c", seq: 1, author: "p", body: "", mentions: [], clientId: "q", createdAtMs: 1, deletedAtMs: 2, replies: 0 }],
		more: false, agentDeliveries: [{ seq: 1, ...agentDelivery }],
	} }, () => "local");
	expect(result).toMatchObject({ messages: [{ agentDelivery }] });
});

describe("suggested replies on a message", () => {
	const message = {
		id: "m", conversation: "dm", seq: 2, author: "agent", body: "Where?\n1. Here\n2. There",
		mentions: [], clientId: "c", createdAtMs: 1, replies: 0,
	};
	const read = (choices: unknown, ask?: unknown) => {
		const result = readHostAnswer({
			answer: "messages", with: { messages: [{ ...message, choices, ask }] },
		}, () => "agent");
		if (!("answer" in result) || result.answer !== "messages") throw new Error("Expected a message page");
		return result.messages[0];
	};

	it("keeps two to six choices in order and leaves the numbered list intact", () => {
		for (const choices of [["Here", "There"], ["😀".repeat(80), "B", "C", "D", "E", "F"]]) {
			expect(read(choices)).toEqual({ ...message, shownAs: "agent", choices });
		}
	});

	it("drops the whole list when any part is invalid", () => {
		for (const choices of [
			undefined, null, "Here", [], ["Here"], ["A", "B", "C", "D", "E", "F", "G"],
			["A", "B", 3], ["A", ""], ["A", "   "], ["A", "B", "A"], ["A", " A "],
			["A", "two\vlines"], ["A", "two\flines"], ["A", "two\u0085lines"], ["A", "two\u2029lines"],
			["A", "two\nlines"], ["A", "two\rlines"], ["A", "two\u2028lines"], ["A", "😀".repeat(81)],
		]) {
			expect(read(choices)).toEqual({ ...message, shownAs: "agent" });
		}
	});

	it("keeps the ask alone even when it has no form", () => {
		const ask = { state: "open" };
		expect(read(["Here", "There"], ask)).toEqual({ ...message, shownAs: "agent", ask });
		expect(read(["Here", "There"], "unknown")).toEqual({ ...message, shownAs: "agent" });
	});
});

it("reads optional quiet interim progress on a personal message page and ignores malformed fields", () => {
	const result = readHostAnswer({
		answer: "messages",
		with: {
			messages: [{ id: "m", conversation: "c", seq: 1, author: "p", body: "Investigate", mentions: [], clientId: "q", createdAtMs: 1, replies: 0 }],
			progress: { explicit: true, summary: "Found the root cause.", updatedAtMs: 5_000, activityAtMs: 6_000 },
			more: false,
		},
	}, () => "local");
	expect(result).toMatchObject({
		answer: "messages",
		progress: { summary: "Found the root cause.", updatedAtMs: 5_000, activityAtMs: 6_000 },
	});
	const older = readHostAnswer({
		answer: "messages",
		with: { messages: [], progress: { summary: "Private transcript", activityAtMs: 6_000 } },
	}, () => "local");
	expect(older).toMatchObject({ progress: { activityAtMs: 6_000 } });
	expect(older).not.toHaveProperty("progress.summary");
	const malformed = readHostAnswer({
		answer: "messages",
		with: {
			messages: [],
			progress: { summary: "   ", activityAtMs: -1 },
			more: false,
		},
	}, () => "local");
	expect(malformed).not.toHaveProperty("progress");
});

// Documents as the core writes them (`crates/dure-app/team/testdata/wire-v1.json`),
// inside the forms the device client hands them over in
// (`src-tauri/src/team/commands.rs`): a read with how it was checked, each
// message marked by how, a reply with the key's use, a watch's news.
const GOLDEN = {
	conversations: {
		answer: "conversations",
		with: {
			items: [
				{
					conversation: { id: "cnv-1", kind: "channel", visibility: "open", name: "general", lastSeq: 7, purgedThrough: 2 },
					lastReadSeq: 5,
					unread: 2,
					mentions: 1,
					notifications: { level: "mentions", mutedUntilMs: 60000 },
				},
				{
					conversation: { id: "cnv-2", kind: "dm", visibility: "private", parties: ["prn-mina", "prn-theo"], lastSeq: 0, purgedThrough: 0 },
					lastReadSeq: 0,
					unread: 0,
					mentions: 0,
				},
			],
			next: "cnv-2",
			validUntilMs: 9000,
		},
	},
	messages: {
		answer: "messages",
		with: {
			messages: [
				{
					id: "msg-2", conversation: "cnv-1", seq: 2, author: "prn-000004", onBehalfOf: ["prn-theo"], body: "",
					mentions: [], clientId: "c-2", createdAtMs: 2000, editedAtMs: 2500, deletedAtMs: 3000, replies: 0,
					notDelivered: [{ agent: "prn-000005", limit: "conversation.agent_run" }],
					shownAs: "agent",
				},
			],
			more: true,
		},
	},
	watched: {
		answer: "watched",
		with: {
			gap: true,
			events: [
				{ seq: 41, event: { event: "conversation", id: "cnv-1", kind: "channel", visibility: "private", name: "plans", lastSeq: 3, purgedThrough: 0 } },
				{ seq: 42, event: { event: "posted", id: "msg-3", conversation: "cnv-1", seq: 3, author: "prn-theo", onBehalfOf: [], body: "looks good", mentions: [], clientId: "c-3", createdAtMs: 4000, replies: 0, shownAs: "signed" } },
				{ seq: 43, event: { event: "reacted", conversation: "cnv-1", seq: 3, reactions: [{ emoji: "🎉", by: ["prn-mina"] }] } },
				{ seq: 44, event: { event: "purged", conversation: "cnv-1", through: 2 } },
				{ seq: 45, event: { event: "entered", conversation: "cnv-1", principal: "prn-zoe" } },
				{ seq: 46, event: { event: "left", conversation: "cnv-1", principal: "prn-zoe" } },
				{ seq: 47, event: { event: "members" } },
			],
			next: 46,
			more: false,
		},
	},
};

const read = (answer: unknown) => ({ read: answer, keyUse: "own" });

describe("readShown", () => {
	it("reads a list of conversations, and what the check found", () => {
		const answer = readShown(
			read({ ...GOLDEN.conversations, with: { ...GOLDEN.conversations.with, dropped: 1, conflicting: [{ id: "cnv-1", told: { id: "cnv-1", kind: "dm", visibility: "private", parties: ["a", "b"] } }, { id: "cnv-2" }, 7] } }),
		);
		expect(answer).toMatchObject({ answer: "conversations", next: "cnv-2" });
		expect("checked" in answer ? answer.checked : undefined).toEqual({
			dropped: 1,
			placeConflicts: [{ id: "cnv-1", told: '["dm","private",["a","b"]]' }, { id: "cnv-2" }],
		});
		expect("refused" in answer || answer.answer !== "conversations" ? [] : answer.items).toHaveLength(2);
	});

	it("reads the direct conversations Dure does not show, and how many were not read yet", () => {
		const answer = readShown(
			read({ ...GOLDEN.conversations, with: { ...GOLDEN.conversations.with, unchecked: ["cnv-3", 7], unasked: 2 } }),
		);
		expect(answer).toMatchObject({ answer: "conversations", unchecked: ["cnv-3"], unasked: 2 });
		const none = readShown(read({ ...GOLDEN.conversations, with: { ...GOLDEN.conversations.with, unasked: -1 } }));
		expect(none).not.toHaveProperty("unchecked");
		expect(none).not.toHaveProperty("unasked");
	});

	it("reads what the reader chose to be alerted by, and a level it has no word for as unknown", () => {
		const items = (with_: unknown) => {
			const answer = readShown(read({ answer: "conversations", with: with_ }));
			return "refused" in answer || answer.answer !== "conversations" ? [] : answer.items;
		};
		const [chose, nothing] = items(GOLDEN.conversations.with);
		expect(chose.notifications).toEqual({ level: "mentions", mutedUntilMs: 60000 });
		expect(nothing).not.toHaveProperty("notifications");
		const [newer] = items({
			items: [{ ...GOLDEN.conversations.with.items[0], notifications: { level: "threads_only", mutedUntilMs: null } }],
		});
		expect(newer.notifications).toEqual({ level: "unknown" });
	});

	it("reads a checked page, each message marked by how it was checked", () => {
		const answer = readShown(read({ ...GOLDEN.messages, with: { ...GOLDEN.messages.with, dropped: 2, memoryBroken: true, membershipConflict: true, placeConflict: true, place: { id: "cnv-1", kind: "channel", visibility: "open" }, missing: 4 } }));
		expect(answer).toMatchObject({
			answer: "messages",
			more: true,
			messages: [{ id: "msg-2", shownAs: "agent", notDelivered: [{ agent: "prn-000005", reason: "conversation.agent_run" }] }],
			missing: 4,
			checked: { dropped: 2, memoryBroken: true, membershipConflict: true, placeConflicts: [{ id: "cnv-1" }] },
		});
	});

	it("reads a message the host says was removed as removed, keeping nothing it said", () => {
		const removed = {
			...GOLDEN.messages.with.messages[0],
			body: "said",
			mentions: ["prn-ray"],
			reactions: [{ emoji: "👍", by: ["prn-ray"] }],
			deletedAtMs: 9,
			shownAs: "removed",
		};
		const answer = readShown(read({ answer: "messages", with: { more: false, dropped: 0, messages: [removed] } }));
		expect(answer).toMatchObject({
			messages: [{ id: "msg-2", shownAs: "removed", body: "", mentions: [], reactions: [], attachments: [] }],
		});
	});

	it("shows no message that did not come checked, nor a field it cannot trust", () => {
		const unchecked = { ...GOLDEN.messages.with.messages[0], shownAs: undefined };
		const lots = { ...GOLDEN.messages.with.messages[0], reactions: "lots" };
		const answer = readShown(read({ answer: "messages", with: { more: false, dropped: 0, messages: [{ id: 1 }, unchecked, lots] } }));
		expect(answer).toMatchObject({ messages: [{ id: "msg-2" }] });
		expect("refused" in answer || answer.answer !== "messages" ? null : answer.messages[0].reactions).toBeUndefined();
	});

	it("reads who is in a conversation by their principals, and where the next page goes on", () => {
		// As `ShownAnswer::ChannelMembers` writes the core's page.
		const page = {
			members: [
				{ principal: "prn-mina", roles: ["conversation.member"] },
				{ principal: 7, roles: [] },
				{ principal: "prn-ray", roles: ["conversation.viewer"] },
			],
			next: "prn-ray",
		};
		expect(readShown(read({ answer: "channel_members", with: page }))).toEqual({
			answer: "channel_members",
			members: ["prn-mina", "prn-ray"],
			next: "prn-ray",
		});
		expect(readShown(read({ answer: "channel_members", with: { members: [] } }))).toEqual({
			answer: "channel_members",
			members: [],
		});
		expect(readShown(read({ answer: "channel_members" }))).toEqual({ refused: { reason: "unreadable" } });
	});

	describe("a time outside what a date can hold", () => {
		const LATEST = 8.64e15;
		const [message] = GOLDEN.messages.with.messages;
		const shown = (...messages: unknown[]) => {
			const answer = readShown(read({ answer: "messages", with: { more: false, messages } }));
			if ("refused" in answer || answer.answer !== "messages") throw new Error(JSON.stringify(answer));
			return answer.messages;
		};

		it("is read up to the bound on both sides, and is missing beyond it", () => {
			const until = (untilMs: number) =>
				shown({ ...message, notDelivered: [{ agent: "prn-a", limit: "agent.posts", untilMs }] })[0].notDelivered;
			for (const ms of [0, LATEST])
				expect(until(ms)).toEqual([{ agent: "prn-a", reason: "agent.posts", untilMs: ms }]);
			for (const ms of [-1, LATEST + 1, Number.MAX_SAFE_INTEGER])
				expect(until(ms)).toEqual([{ agent: "prn-a", reason: "agent.posts" }]);
		});

		it("leaves the message it was edited at in place, without that time", () => {
			const { deletedAtMs: _deleted, ...live } = message;
			const [edited] = shown({ ...live, body: "hello", editedAtMs: LATEST + 1 });
			expect(edited).toMatchObject({ id: "msg-2", body: "hello", createdAtMs: 2000 });
			expect(edited).not.toHaveProperty("editedAtMs");
		});

		it("holds the end of a mute at the latest one, and takes none from before 1970", () => {
			const muted = (mutedUntilMs: number) => {
				const [item] = GOLDEN.conversations.with.items;
				const answer = readShown(read({ answer: "conversations", with: { items: [{ ...item, notifications: { level: "all", mutedUntilMs } }] } }));
				if ("refused" in answer || answer.answer !== "conversations") throw new Error(JSON.stringify(answer));
				return answer.items[0].notifications;
			};
			for (const ms of [LATEST, LATEST + 1, Number.MAX_SAFE_INTEGER, 2 ** 63])
				expect(muted(ms)).toEqual({ level: "all", mutedUntilMs: LATEST });
			expect(muted(-1)).toEqual({ level: "all" });
		});

		it("leaves a deleted message deleted", () => {
			expect(shown({ ...message, deletedAtMs: LATEST + 1 })).toMatchObject([{ id: "msg-2", deletedAtMs: 2000 }]);
		});

		it("takes out the one message that was written then, and no other", () => {
			const at = (id: string, seq: number, createdAtMs: number) => ({ ...message, id, seq, createdAtMs });
			const messages = [at("msg-1", 1, 1000), at("msg-2", 2, LATEST + 1), at("msg-3", 3, -1), at("msg-4", 4, 4000)];
			expect(shown(...messages).map((each) => each.id)).toEqual(["msg-1", "msg-4"]);
		});
	});

	it("reads the conversations by their newest message, and where the next page goes on", () => {
		const agent = { principal: "prn-000004", kind: "agent", agentId: "agent-1", name: "Reviewer", here: true, provider: "codex", project: "storefront" };
		const newest = { seq: 7, atMs: 3000, author: "prn-000004", text: "Which tokens stay?", files: 2 };
		const dm = { conversation: "cnv-1", kind: "dm", with: [agent], newest, unread: 2, asking: 1, lastReadSeq: 5 };
		const page = { organizationId: "org-1", items: [dm], next: { atMs: 3000, conversation: "cnv-1" } };
		const recent = (with_: unknown) => readHostAnswer({ answer: "recent", with: with_ }, () => "agent");

		expect(recent(page)).toEqual({
			answer: "recent",
			items: [
				{
					conversation: "cnv-1",
					kind: "dm",
					with: [agent],
					newest,
					unread: 2,
					asking: 1,
					lastReadSeq: 5,
				},
			],
			next: { atMs: 3000, conversation: "cnv-1" },
		});

		const { asking: _asking, ...before } = dm;
		const gone = { ...before, with: [{ ...agent, here: false }] };
		expect(recent({ organizationId: "org-1", items: [gone] })).toStrictEqual({ answer: "recent", items: [gone] });
		// A provider this build has no logo for, and an older computer that names none.
		const { provider: _provider, project: _project, ...bare } = agent;
		for (const party of [{ ...bare, provider: "newcomer" }, bare]) {
			expect(recent({ organizationId: "org-1", items: [{ ...before, with: [party] }] })).toStrictEqual({
				answer: "recent",
				items: [{ ...before, with: [bare] }],
			});
		}
	});

	it("leaves out a conversation of a kind it has no words for, or without a newest message", () => {
		const newest = { seq: 1, atMs: 1, author: "prn-1", text: "hi", files: 0 };
		const row = { conversation: "cnv-1", kind: "dm", with: [], newest, unread: 4, lastReadSeq: 0 };
		const items = [{ ...row, kind: "room" }, { ...row, newest: { ...newest, atMs: "soon" } }, { ...row, newest: { ...newest, atMs: 8.64e15 + 1 } }, { ...row, conversation: 3 }, 7];
		expect(readHostAnswer({ answer: "recent", with: { organizationId: "org-1", items } }, () => "agent")).toEqual({
			answer: "recent",
			items: [],
		});
	});

	it("reads what it does not know as unreadable", () => {
		expect(readShown(read({ answer: "something_new", with: { x: 1 } }))).toEqual({ refused: { reason: "unreadable" } });
		expect(readShown("not a document")).toEqual({ refused: { reason: "unreadable" } });
	});
});

describe("readTeamError", () => {
	it.each([
		[{ refused: "denied", why: "no_grant" }, { reason: "denied" }],
		[{ refused: "invalid_body", why: "too_long" }, { reason: "invalid_body.too_long" }],
		[{ refused: "invalid_name", why: "invisible_character" }, { reason: "invalid_name.invisible_character" }],
		[{ refused: "limited", why: { limit: "member.mentions", digest: false, untilMs: 600000 } }, { reason: "member.mentions", untilMs: 600000 }],
		[{ refused: "limited", why: { limit: "member.storage", digest: false, untilMs: null } }, { reason: "member.storage" }],
		[{ refused: "unknown_message" }, { reason: "unknown_message" }],
		[{ refused: "busy", why: { retryAfterMs: 2000 } }, { reason: "busy", retryAfterMs: 2000 }],
		[{ refused: "busy" }, { reason: "busy" }],
	])("a host's refusal %j is said as %j", (refusal, notice) => {
		expect(readTeamError({ code: "team_refused", refusal })).toEqual({ refused: notice });
	});

	it("says the app's own reasons by their code", () => {
		expect(readTeamError({ code: "team_unreachable" })).toEqual({ refused: { reason: "unavailable" } });
		expect(readTeamError({ code: "team_not_confirmed", because: "cancelled" })).toEqual({ refused: { reason: "presence.cancelled" } });
		expect(readTeamError({ code: "cloud_task_private", message: "The backend's own words" })).toEqual({
			refused: { reason: "cloud_task_private" },
		});
		expect(readTeamError({ code: "team_memory_holds" })).toEqual({ refused: { reason: "memory_holds" } });
		// What this app's own record or rules do not allow, by why.
		expect(readTeamError({ code: "team_not_allowed", because: "link.spent" })).toEqual({ refused: { reason: "link.spent" } });
		expect(readTeamError({ code: "team_not_allowed", because: "display_name.digits" })).toEqual({
			refused: { reason: "display_name.digits" },
		});
		expect(readTeamError({ code: "team_not_allowed" })).toEqual({ refused: { reason: "not_allowed" } });
		// This computer's hub, by why it did not host.
		expect(readTeamError({ code: "team_hosting_failed", because: "route" })).toEqual({
			refused: { reason: "hosting.route" },
		});
		expect(readTeamError({ code: "team_not_founded" })).toEqual({ refused: { reason: "not_founded" } });
		expect(readTeamError({ code: "team_founding_unsettled" })).toEqual({
			refused: { reason: "founding_unsettled" },
		});
		expect(readTeamError({ code: "team_not_sent", because: "team_unreachable" })).toEqual({ refused: { reason: "not_sent" } });
		expect(readTeamError("not an error")).toEqual({ refused: { reason: "unreadable" } });
	});
});

describe("readNews", () => {
	const watched = { news: "watched", gap: true, events: GOLDEN.watched.with.events.map((entry) => entry.event), more: false, dropped: 0 };

	it("leaves out a post written at a time no date can hold, and no other news", () => {
		const events = watched.events.map((event) =>
			event.event === "posted" ? { ...event, createdAtMs: 8.64e15 + 1 } : event,
		);
		const news = readNews({ ...watched, events });
		expect(news.news === "watched" && news.watched.events.map((event) => event.event)).toEqual([
			"conversation", "unknown", "reacted", "purged", "entered", "left", "members",
		]);
	});

	it("reads every event the client folds in, and keeps no log number", () => {
		const news = readNews(watched);
		expect(news.news).toBe("watched");
		if (news.news !== "watched") return;
		expect(news.watched.gap).toBe(true);
		expect(news.watched.events.map((event) => event.event)).toEqual([
			"conversation", "posted", "reacted", "purged", "entered", "left", "members",
		]);
		expect(Object.keys(news.watched).sort()).toEqual(["events", "gap"]);
	});

	it("reads a message event that did not come checked, or a newer event, as unknown", () => {
		const unchecked = { ...watched.events[1], shownAs: undefined };
		const news = readNews({ ...watched, events: [unchecked, { event: "dreamed" }], memoryBroken: true });
		expect(news).toMatchObject({
			news: "watched",
			watched: { events: [{ event: "unknown" }, { event: "unknown" }], checked: { memoryBroken: true } },
		});
	});

	it("reads an ended watch by its code, and anything else as nothing to act on", () => {
		expect(readNews({ news: "ended", code: "team_removed" })).toEqual({ news: "ended", code: "team_removed" });
		expect(readNews({ news: "key_use", keyUse: "elsewhere" })).toEqual({ news: "other" });
		expect(readNews({ news: "watched", gap: true })).toEqual({ news: "other" });
	});
});

describe("readReplied", () => {
	it("reads what a command answered", () => {
		const replied = (reply: unknown) => readReplied({ reply, keyUse: "own" });
		expect(replied({ reply: "done" })).toEqual({ reply: "done" });
		expect(replied({ reply: "conversation", id: "cnv-9" })).toEqual({ reply: "conversation", id: "cnv-9" });
		expect(replied({ reply: "posted", seq: 4, notDelivered: [{ agent: "a", limit: "agent.incoming", untilMs: 9 }] })).toEqual({
			reply: "posted",
			seq: 4,
			notDelivered: [{ agent: "a", reason: "agent.incoming", untilMs: 9 }],
		});
		expect(replied({ reply: "uploaded", attachment: "x" })).toEqual({ reply: "unknown" });
	});
});

describe("readPeople", () => {
	it("reads people by a name it can read or their handle, with their roles in the log and whether they are gone", () => {
		expect(
			readPeople({ people: [
				{ principal: "prn-mina", name: "Mina Park", handle: "mina", role: "organization.owner" },
				{ principal: "prn-theo", handle: "theo", role: "organization.member" },
				{ principal: "prn-ann", handle: "ann", role: "organization.viewer" },
				// A role this build has no word for is a member's.
				{ principal: "prn-max", handle: "max", role: "organization.auditor" },
				{ principal: "prn-zoe", name: "Zoe", handle: "zoe", role: "organization.member", gone: true },
				{ handle: "nobody" },
			] }),
		).toEqual({ answer: "people", people: [
			{ kind: "person", id: "prn-mina", name: "Mina Park", handle: "mina", role: "owner" },
			{ kind: "person", id: "prn-theo", name: "theo", handle: "theo", role: "member" },
			{ kind: "person", id: "prn-ann", name: "ann", handle: "ann", role: "viewer" },
			{ kind: "person", id: "prn-max", name: "max", handle: "max", role: "member" },
			{ kind: "person", id: "prn-zoe", name: "Zoe", handle: "zoe", role: "member", gone: true },
		] });
	});

	it("says whether the host has another member log than the one this app followed, when it was read to its end", () => {
		const said = (membershipConflict?: unknown) => readPeople({ people: [], membershipConflict }).checked;
		expect(said(true)).toEqual({ membershipConflict: true });
		expect(said(false)).toEqual({ membershipConflict: false });
		expect(said()).toBeUndefined();
	});

	it("reads what was lost when the host was put back from an older copy, by name and handle, and whether the list may be out of date", () => {
		const ada = { principal: "prn-ada", handle: "ada", name: "Ada" };
		const bo = { principal: "prn-bo", handle: "bo" };
		const answer = readPeople({
			people: [],
			outOfDate: true,
			restored: {
				lost: [
					{ kind: "removal", person: bo, by: ada, action: "remove" },
					{ kind: "admission", person: bo, by: ada, action: "invite" },
					{ kind: "leave", person: ada },
					// What this build does not read goes: a kind it has no word
					// for, an action it can't take, a row without its person.
					{ kind: "transfer", person: bo },
					{ kind: "removal", by: ada },
					// A removal must say who made it; an empty name is none.
					{ kind: "removal", person: bo },
					{ kind: "leave", person: { principal: "prn-cy", handle: "" } },
				],
				sending: true,
				setAsideRefused: true,
			},
		});
		expect(answer.outOfDate).toBe(true);
		expect(answer.restored).toEqual({
			lost: [
				{ kind: "removal", person: bo, by: ada, action: "remove" },
				{ kind: "admission", person: bo, by: ada, action: "invite" },
				{ kind: "leave", person: ada },
			],
			sending: true,
			setAsideRefused: true,
		});
		expect(readPeople({ people: [], restored: { lost: [], cannotTell: true } }).restored).toEqual({
			lost: [],
			cannotTell: true,
		});
		// An action this build can't take is not offered.
		expect(
			readPeople({ people: [], restored: { lost: [{ kind: "leave", person: ada, action: "rejoin" }] } }).restored
				?.lost[0],
		).toEqual({ kind: "leave", person: ada });
		// Nothing to tell, and nothing out of date.
		expect(readPeople({ people: [], restored: { lost: [] } }).restored).toBeUndefined();
		expect(readPeople({ people: [] })).toEqual({ answer: "people", people: [] });
	});
});

describe("the changes this device kept", () => {
	// As `pending_tests.rs` and `commands_tests.rs` write them.
	it("reads a kept post with its words and whom it mentions", () => {
		const kept = { conversation: "general", change: "post", message: "c-a", body: "hello @ada", mentions: ["prn-ada"] };
		expect(readUnsent([{ ...kept, revision: 0 }, { change: "post" }])).toEqual([kept]);
	});

	it("reads each refusal of those sent again by its message", () => {
		const refused = [
			{ message: "c-1", code: "team_refused", refusal: { refused: "invalid_body", why: "too_long" } },
			{ code: "team_refused" },
		];
		expect(readAgain({ answered: 1, refused, unsent: 0 })).toEqual({
			answered: 1,
			refused: [{ message: "c-1", notice: { reason: "invalid_body.too_long" } }],
			unsent: 0,
		});
		expect(readAgain({ answered: 1, refused: 1, unsent: 0 })).toEqual({ refused: expect.anything() });
	});

	it("reads what the person may sign again of their own changes, in the order they will be signed", () => {
		const eve = { principal: "prn-eve", handle: "eve", name: "Eve" };
		const zed = { principal: "prn-zed", handle: "zed" };
		const own = (value: unknown) => readPeople({ people: [], restored: { lost: [], own: value } }).restored?.own;
		expect(
			own({
				state: "sign",
				changes: [
					{ kind: "removal", person: eve },
					{ kind: "admission", person: zed, role: "organization.member" },
					// An admission says what as; a kind this build has no word for goes.
					{ kind: "admission", person: zed },
					{ kind: "leave", person: eve },
				],
				cannot: [
					{ change: { kind: "admission", person: eve, role: "organization.owner" }, why: "ownerUnbound" },
					{ change: { kind: "removal", person: zed }, why: "somethingNew" },
					// What can't be signed keeps an admission to a role with no word.
					{ change: { kind: "admission", person: zed, role: "organization.auditor" }, why: "unknownRole" },
				],
			}),
		).toEqual({
			state: "sign",
			changes: [
				{ kind: "removal", person: eve },
				{ kind: "admission", person: zed, role: "member" },
			],
			cannot: [
				{ change: { kind: "admission", person: eve, role: "owner" }, why: "ownerUnbound" },
				{ change: { kind: "admission", person: zed }, why: "unknownRole" },
			],
		});
		expect(own({ state: "notAnOwner", back: { by: "owner", owner: eve } })).toEqual({
			state: "notAnOwner",
			back: { by: "owner", owner: eve },
		});
		expect(own({ state: "notAnOwner", back: { by: "newInvite" } })).toEqual({
			state: "notAnOwner",
			back: { by: "newInvite" },
		});
		expect(own({ state: "unread" })).toEqual({ state: "unread" });
		expect(own({ state: "sign", changes: [], cannot: [] })).toBeUndefined();
		expect(own({ state: "elsewhere" })).toBeUndefined();
		expect(readPeople({ people: [], restored: { lost: [], noOwnerLeft: true } }).restored).toEqual({
			lost: [],
			noOwnerLeft: true,
		});
	});

	it("reads what signing again came to", () => {
		expect(readSignedAgain({ signed: 2 })).toEqual({ signed: 2 });
		expect(readSignedAgain({ signed: 1, moved: true })).toEqual({ signed: 1, moved: true });
		expect(readSignedAgain(null)).toEqual({ signed: 0 });
		expect(readSignedAgain({ signed: 0, unsigned: "notAnOwner" })).toEqual({ signed: 0, unsigned: "notAnOwner" });
		expect(readSignedAgain({ signed: 0, unsigned: "elsewhere" })).toEqual({ signed: 0 });
		expect(readSignedAgain({ signed: 1, stopped: { code: "team_refused", refusal: { refused: "key_in_use" } } }).stopped).toBeTruthy();
	});
});

describe("what is kept of a post without an answer", () => {
	it("is all of it: what it answers and its files too", () => {
		const said = {
			conversation: "cnv-1",
			body: "The plan.",
			mentions: ["prn-a"],
			answers: { seq: 4, value: { kind: "select", optionIds: ["o2"] as string[] } },
			attachments: [{ id: "att-1", name: "plan.md", mediaType: "text/markdown", bytes: 9, sha256: "ab" }],
		} as const;
		expect(keptChange({ do: "post", clientId: "c-1", ...said })).toEqual({ change: "post", message: "c-1", ...said });
	});
});
