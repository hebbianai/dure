import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import { forgetAgentChannel, rememberAgentChannel } from "@/lib/team/agentChannels";
import { catchUpPlan, caughtUpAlerts } from "@/lib/team/chatAlertCatchUp";
import {
	alertsByChoice,
	type ChatAlert,
	chatAlertCandidates,
	chatAlertEventId,
	chatAlertNotices,
	listedAlert,
	senderName,
	unlistedMessages,
	waitingAlertAfter,
	waitingMessageAfter,
} from "@/lib/team/chatAlerts";
import type { TeamEvent, TeamWatched } from "@/lib/team/client/contract";
import {
	applyWatched,
	emptyWorkspace,
	withAnswer,
	withReadMark,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import { conversationKey, type TeamListedConversation, type TeamMessage } from "@/lib/team/teamModel";
import { needYouOnly, sameTeamUnread, teamUnreadCount } from "@/lib/team/teamUnread";

const message = (
	conversation: string,
	seq: number,
	extra: Partial<TeamMessage> = {},
): TeamMessage => ({
	id: `m${seq}`,
	conversation,
	seq,
	author: "ray",
	body: `message ${seq}`,
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: seq,
	replies: 0,
	shownAs: "signed",
	...extra,
});

type Listed = Omit<TeamListedConversation, "granted" | "key">;

const design: Listed = {
	conversation: {
		id: "design",
		kind: "channel",
		visibility: "open",
		name: "design",
		lastSeq: 4,
	},
	lastReadSeq: 4,
	unread: 0,
	mentions: 0,
};
const withRay: Listed = {
	conversation: {
		id: "dm-ray",
		kind: "dm",
		visibility: "private",
		parties: ["mina", "ray"],
		lastSeq: 2,
	},
	lastReadSeq: 2,
	unread: 0,
	mentions: 0,
};
const notMine: Listed = {
	conversation: {
		id: "dm-other",
		kind: "dm",
		visibility: "private",
		parties: ["ray", "zoe"],
		lastSeq: 0,
	},
	lastReadSeq: 0,
	unread: 0,
	mentions: 0,
};

/** Mina's workspace: a channel and a direct conversation with Ray. */
function held(items: Listed[] = [design, withRay, notMine]): WorkspaceState {
	let state = emptyWorkspace({
		id: "studio",
		name: "Studio",
		principal: "mina",
	});
	state = withAnswer(
		state,
		{ answer: "conversations", items },
		{ read: "conversations", replace: true },
	);
	return withAnswer(
		state,
		{
			answer: "people",
			people: [
				{ kind: "person", id: "mina", name: "Mina", handle: "mina" },
				{ kind: "person", id: "ray", name: "Ray Kim", handle: "ray" },
			],
		},
		{ read: "people" },
	);
}

const batch = (events: TeamEvent[], gap = false): TeamWatched => ({
	gap,
	events,
});

function alertsOf(before: WorkspaceState, watched: TeamWatched, nowMs = 0) {
	return chatAlertCandidates(
		before,
		watched,
		applyWatched(before, watched),
		nowMs,
	);
}

describe("a teammate's question for a local agent", () => {
	const link = { agentId: "local-agent", agentName: "design", organization: "studio", conversation: "design" };
	beforeEach(async () => {
		await rememberAgentChannel(link);
	});
	afterEach(() => forgetAgentChannel("studio"));

	const privateChannel = {
		...design,
		conversation: { ...design.conversation, visibility: "private" as const },
	};
	const mina = { kind: "person", id: "mina", role: "owner", name: "Mina", handle: "mina" } as const;
	const ray = { kind: "person", id: "ray", role: "member", name: "Ray", handle: "ray" } as const;
	const owner = (channel: Listed = privateChannel) => withAnswer(
		withAnswer(
			emptyWorkspace({ id: "studio", principal: "mina", founded: true, manages: true }),
			{ answer: "conversations", items: [channel] },
			{ read: "conversations", replace: true },
		),
		{ answer: "people", people: [mina, ray] },
		{ read: "people" },
	);
	const count = (state: WorkspaceState) => teamUnreadCount({
		read: true, workspaces: new Map([[state.workspace.id, state]]),
	}, 0);
	const question = message("design", 5);
	const followUp = message("design", 6, { threadRoot: 5, mentions: ["mina"] });
	const asked = batch([{ event: "posted", message: question }, { event: "posted", message: followUp }]);

	it("alerts without a mention, live or on catch-up, and counts a mentioned reply in Work just once", () => {
		const before = owner();
		const after = applyWatched(before, asked);
		const alerts = alertsOf(before, asked);
		expect(alerts).toMatchObject([{ reason: "direct" }, { reason: "mention", thread: 5 }]);
		expect(catchUpPlan(after, new Map(), 0).reads).toEqual([{ conversation: "design", after: 4 }]);
		expect(caughtUpAlerts([question, followUp], 4, after, 0)).toEqual(alerts);
		const unread = count(after);
		expect(unread).toEqual({
			channels: 0, agents: 1, unreadFrom: ["local-agent"],
			teammateQuestions: new Map([[conversationKey("studio", "design"), "local-agent"]]),
		});
		expect(needYouOnly(["local-agent"], unread)).toBe(0);
		expect(sameTeamUnread(unread, { ...unread, teammateQuestions: undefined })).toBe(false);
	});

	it("keeps one Work mark for a second question across an owner reply and a read in Channels", async () => {
		const replied = applyWatched(owner(), batch([
			{ event: "posted", message: question },
			{ event: "posted", message: message("design", 6) },
			{ event: "posted", message: message("design", 7, { threadRoot: 5, author: "mina" }) },
		]));
		await rememberAgentChannel({ ...link, through: 5 });
		const answeredFirst = withReadMark(replied, "design", 5);
		expect(answeredFirst.listed.get("design")?.unread).toBe(2);
		expect(count(answeredFirst)).toMatchObject({ agents: 1, channels: 0, unreadFrom: ["local-agent"] });
		const opened = withReadMark(answeredFirst, "design", 7);
		expect(opened.listed.get("design")?.unread).toBe(0);
		expect(count(opened)).toEqual(count(answeredFirst));
		expect(catchUpPlan(opened, new Map(), 0).reads).toEqual([]);
		await rememberAgentChannel({ ...link, through: 7 });
		expect(count(opened)).toEqual({ channels: 0, agents: 0, unreadFrom: [] });
		expect(count(answeredFirst)).toEqual(count(opened));
	});

	it("respects mentions-only and muted channels, and never alerts the owner's own message", () => {
		const mentions = owner({ ...privateChannel, notifications: { level: "mentions" } });
		expect(alertsOf(mentions, asked)).toMatchObject([{ reason: "mention" }]);
		expect(count(applyWatched(mentions, asked)).agents).toBe(1);
		expect(count(applyWatched(mentions, batch([{ event: "posted", message: question }]))).agents).toBe(0);
		const muted = owner({ ...privateChannel, notifications: { level: "all", mutedUntilMs: 5 } });
		expect(alertsOf(muted, asked)).toEqual([]);
		expect(count(applyWatched(muted, asked)).agents).toBe(0);
		expect(alertsOf(owner(), batch([{ event: "posted", message: { ...question, author: "mina" } }]))).toEqual([]);
	});

	it("keeps other workspaces and repurposed channels out of Work", () => {
		const before = owner();
		for (const unrelated of [
			owner(design),
			owner({ ...privateChannel, conversation: { ...privateChannel.conversation, name: "other" } }),
			{ ...before, workspace: { ...before.workspace, id: "elsewhere" } },
			{ ...before, workspace: { ...before.workspace, manages: false } },
			{ ...before, workspace: { ...before.workspace, personal: true } },
		]) {
			expect(alertsOf(unrelated, batch([{ event: "posted", message: question }]))).toEqual([]);
			expect(count(applyWatched(unrelated, asked)).agents).toBe(0);
		}
	});

	it("falls back to ordinary channel mentions if the pair no longer holds", () => {
		const before = owner();
		for (const changed of [
			withAnswer(before, { answer: "people", people: [mina, { ...ray, gone: true }] }, { read: "people" }),
			withAnswer(before, { answer: "people", people: [mina, ray, { ...ray, id: "other" }] }, { read: "people" }),
			{ ...before, members: new Map([["design", ["mina"]]]) },
			{ ...before, members: new Map([["design", ["mina", "ray", "other"]]]) },
			{ ...before, membershipConflict: true },
		]) {
			expect(alertsOf(changed, asked)).toMatchObject([{ reason: "mention", thread: 5 }]);
			expect(count(applyWatched(changed, asked))).toEqual({ agents: 0, channels: 1, unreadFrom: [] });
		}
	});
});

describe("chatAlertCandidates", () => {
	it("alerts a direct message and a mention, each for its strongest reason", () => {
		const alerts = alertsOf(
			held(),
			batch([
				{
					event: "posted",
					message: message("dm-ray", 3, { body: "**Lunch?**\nsecond line" }),
				},
				{
					event: "posted",
					message: message("design", 5, { mentions: ["mina"] }),
				},
				{
					event: "posted",
					message: message("dm-ray", 4, { mentions: ["mina"], threadRoot: 3 }),
				},
			]),
		);
		expect(alerts).toEqual([
			{
				organization: "studio",
				conversation: "dm-ray",
				seq: 3,
				reason: "direct",
				author: "ray",
				preview: "Lunch?",
			},
			{
				organization: "studio",
				conversation: "design",
				seq: 5,
				reason: "mention",
				author: "ray",
				channel: "design",
				preview: "message 5",
			},
			{
				organization: "studio",
				conversation: "dm-ray",
				seq: 4,
				thread: 3,
				reason: "mention",
				author: "ray",
				preview: "message 4",
			},
		]);
	});

	it("does not alert by being in a channel, nor someone else's direct conversation", () => {
		expect(
			alertsOf(
				held(),
				batch([
					{ event: "posted", message: message("design", 5) },
					{ event: "posted", message: message("dm-other", 1) },
				]),
			),
		).toEqual([]);
	});

	it("never alerts the person's own message, nor one no person signed", () => {
		const alerts = alertsOf(
			held(),
			batch([
				{ event: "posted", message: message("dm-ray", 3, { author: "mina" }) },
				{
					event: "posted",
					message: message("dm-ray", 4, {
						shownAs: "agent",
						author: "agt-1",
						mentions: ["mina"],
					}),
				},
				{
					event: "posted",
					message: message("dm-ray", 5, { shownAs: undefined }),
				},
				{
					event: "posted",
					message: message("dm-ray", 6, { shownAs: "removed", body: "" }),
				},
			]),
		);
		expect(alerts).toEqual([]);
	});

	it("alerts only what is newer than the newest message it knew of, so a watch told again never alerts twice", () => {
		const before = held();
		const first = batch([{ event: "posted", message: message("dm-ray", 3) }]);
		expect(alertsOf(before, first)).toHaveLength(1);
		const after = applyWatched(before, first);
		// The watch came back from its cursor and told the same post again.
		expect(alertsOf(after, first)).toEqual([]);
		// One the list already counted when it was read.
		expect(
			alertsOf(
				before,
				batch([{ event: "posted", message: message("dm-ray", 2) }]),
			),
		).toEqual([]);
	});

	it("alerts nothing a gap brings: what was passed over is read again", () => {
		expect(
			alertsOf(
				held(),
				batch([{ event: "posted", message: message("dm-ray", 3) }], true),
			),
		).toEqual([]);
	});

	it("alerts the first message of a direct conversation the batch opened", () => {
		const opened = {
			id: "dm-new",
			kind: "dm" as const,
			visibility: "private" as const,
			parties: ["ray", "mina"] as const,
			lastSeq: 1,
		};
		const alerts = alertsOf(
			held(),
			batch([
				{ event: "conversation", conversation: opened },
				{ event: "posted", message: message("dm-new", 1) },
			]),
		);
		expect(alerts.map((alert) => [alert.conversation, alert.reason])).toEqual([
			["dm-new", "direct"],
		]);
	});

	it("does not alert what was deleted, taken down or edited away later in the same batch", () => {
		const alerts = alertsOf(
			held(),
			batch([
				{ event: "posted", message: message("dm-ray", 3) },
				{
					event: "posted",
					message: message("design", 5, { mentions: ["mina"] }),
				},
				{
					event: "posted",
					message: message("design", 6, { mentions: ["mina"] }),
				},
				{
					event: "posted",
					message: message("design", 7, { mentions: ["mina"] }),
				},
				{
					event: "deleted",
					message: message("dm-ray", 3, { body: "", deletedAtMs: 9 }),
				},
				{
					event: "edited",
					message: message("design", 5, { body: "never mind", editedAtMs: 9 }),
				},
				{
					event: "edited",
					message: message("design", 6, {
						shownAs: "removed",
						body: "",
						mentions: [],
					}),
				},
				{
					event: "edited",
					message: message("design", 7, {
						body: "fixed typo, @mina",
						mentions: ["mina"],
					}),
				},
			]),
		);
		expect(alerts.map((alert) => [alert.seq, alert.preview])).toEqual([
			[7, "fixed typo, @mina"],
		]);
	});

	it("follows what the person chose for the conversation", () => {
		const mutedUntil = {
			...withRay,
			notifications: { level: "all" as const, mutedUntilMs: 1_000 },
		};
		const mentionsOnly = {
			...design,
			notifications: { level: "mentions" as const },
		};
		const before = held([mentionsOnly, mutedUntil]);
		const posts = batch([
			{ event: "posted", message: message("dm-ray", 3) },
			{
				event: "posted",
				message: message("design", 5, { mentions: ["mina"] }),
			},
		]);
		expect(
			alertsOf(before, posts, 999).map((alert) => alert.conversation),
		).toEqual(["design"]);
		expect(
			alertsOf(before, posts, 1_000).map((alert) => alert.conversation),
		).toEqual(["dm-ray", "design"]);
	});
});

describe("a message before its conversation is listed", () => {
	const start = held([]);
	const brought = batch([
		{ event: "posted", message: message("dm-ray", 3) },
		{ event: "posted", message: message("design", 5, { mentions: ["mina"] }) },
		{ event: "posted", message: message("dm-ray", 4, { author: "mina" }) },
		{
			event: "posted",
			message: message("dm-ray", 6, { shownAs: "removed", body: "" }),
		},
	]);
	const after = applyWatched(start, brought);

	it("is no alert yet, and waits for the list unless it is the person's own or not signed", () => {
		expect(chatAlertCandidates(start, brought, after, 0)).toEqual([]);
		expect(unlistedMessages(brought, after).map((each) => each.seq)).toEqual([
			3, 5,
		]);
		expect(unlistedMessages({ ...brought, gap: true }, after)).toEqual([]);
		expect(unlistedMessages(brought, held())).toEqual([]);
	});

	it("alerts by what the list says once it is in, while it is unread", () => {
		const dm = message("dm-ray", 3);
		expect(listedAlert(dm, held(), 0)).toMatchObject({
			reason: "direct",
			seq: 3,
		});
		expect(
			listedAlert(dm, held([design, { ...withRay, lastReadSeq: 3 }]), 0),
		).toBeUndefined();
		expect(
			listedAlert(
				message("design", 5, { mentions: ["mina"] }),
				held([{ ...design, notifications: { level: "none" } }, withRay]),
				0,
			),
		).toBeUndefined();
		expect(listedAlert(dm, held([design]), 0)).toBeUndefined();
	});

	it("reads as a later batch leaves it while it waits, and goes when purged", () => {
		const waiting = message("dm-ray", 3);
		const edited = message("dm-ray", 3, { body: "fixed", editedAtMs: 9 });
		expect(
			waitingMessageAfter(
				waiting,
				"studio",
				batch([{ event: "edited", message: edited }]),
				after,
			),
		).toBe(edited);
		expect(
			waitingMessageAfter(
				waiting,
				"studio",
				batch([{ event: "purged", conversation: "dm-ray", through: 3 }]),
				after,
			),
		).toBeUndefined();
		expect(
			waitingMessageAfter(
				waiting,
				"harbor",
				batch([{ event: "edited", message: edited }]),
				after,
			),
		).toBe(waiting);
	});
});

describe("waitingAlertAfter", () => {
	const before = held();
	const brought = batch([
		{ event: "posted", message: message("design", 5, { mentions: ["mina"] }) },
	]);
	const state = applyWatched(before, brought);
	const [found] = chatAlertCandidates(before, brought, state, 0);
	const waiting = { ...found, sender: "Ray Kim" };
	const later = (events: TeamEvent[]) =>
		waitingAlertAfter(
			waiting,
			batch(events),
			applyWatched(state, batch(events)),
			0,
		);

	it("stays as it was when a later batch does not touch its message", () => {
		expect(
			later([
				{ event: "posted", message: message("design", 6) },
				{ event: "edited", message: message("design", 4, { body: "other" }) },
				{ event: "deleted", message: message("dm-ray", 5, { deletedAtMs: 9 }) },
			]),
		).toBe(waiting);
	});

	it("reads as its message does after an edit that still names the person", () => {
		expect(
			later([
				{
					event: "edited",
					message: message("design", 5, {
						body: "**Now** at 3",
						mentions: ["mina"],
						editedAtMs: 9,
					}),
				},
			]),
		).toEqual({ ...waiting, preview: "Now at 3" });
	});

	it("goes when its message is deleted, taken down, or edited so it names the person no more", () => {
		expect(
			later([
				{
					event: "deleted",
					message: message("design", 5, { deletedAtMs: 9, body: "" }),
				},
			]),
		).toBeUndefined();
		expect(
			later([
				{
					event: "edited",
					message: message("design", 5, { shownAs: "removed", body: "" }),
				},
			]),
		).toBeUndefined();
		expect(
			later([
				{ event: "edited", message: message("design", 5, { editedAtMs: 9 }) },
			]),
		).toBeUndefined();
	});

	it("goes when its conversation is purged through it, and stays when purged before it", () => {
		expect(
			later([{ event: "purged", conversation: "design", through: 5 }]),
		).toBeUndefined();
		expect(
			later([{ event: "purged", conversation: "design", through: 4 }]),
		).toBe(waiting);
		expect(
			later([{ event: "purged", conversation: "dm-ray", through: 9 }]),
		).toBe(waiting);
	});

	it("stays as it was for a batch of another workspace", () => {
		const elsewhere = { ...waiting, organization: "harbor" };
		const events: TeamEvent[] = [
			{ event: "deleted", message: message("design", 5, { deletedAtMs: 9 }) },
		];
		expect(
			waitingAlertAfter(
				elsewhere,
				batch(events),
				applyWatched(state, batch(events)),
				0,
			),
		).toBe(elsewhere);
	});
});

describe("alertsByChoice", () => {
	it("lets through what each level lets through, as the core does", () => {
		const reasons = ["mention", "direct"] as const;
		const allowed = (level: "all" | "mentions" | "none" | "unknown") =>
			reasons.filter((reason) => alertsByChoice(reason, { level }, 0));
		expect(
			reasons.filter((reason) => alertsByChoice(reason, undefined, 0)),
		).toEqual(["mention", "direct"]);
		expect(allowed("all")).toEqual(["mention", "direct"]);
		expect(allowed("mentions")).toEqual(["mention"]);
		// A level this build does not know was chosen by someone: as mentions.
		expect(allowed("unknown")).toEqual(["mention"]);
		expect(allowed("none")).toEqual([]);
		expect(
			alertsByChoice("mention", { level: "all", mutedUntilMs: 5 }, 4),
		).toBe(false);
		expect(
			alertsByChoice("mention", { level: "all", mutedUntilMs: 5 }, 5),
		).toBe(true);
	});
});

describe("senderName", () => {
	it("is a person's name from the followed log, and nothing for anyone it does not name", () => {
		expect(senderName(held(), "ray")).toBe("Ray Kim");
		expect(senderName(held(), "zoe")).toBeUndefined();
		expect(senderName(undefined, "ray")).toBeUndefined();
	});
});

describe("chatAlertNotices", () => {
	beforeEach(() => setLang("en"));

	const alert = (seq: number, extra: Partial<ChatAlert> = {}): ChatAlert => ({
		organization: "studio",
		conversation: "dm-ray",
		seq,
		reason: "direct",
		author: "ray",
		sender: "Ray Kim",
		preview: `message ${seq}`,
		...extra,
	});

	it("says who wrote it, the channel of a mention, and its first line", () => {
		expect(
			chatAlertNotices([
				alert(3),
				alert(5, {
					conversation: "design",
					reason: "mention",
					channel: "design",
				}),
				alert(6, { preview: "" }),
			]),
		).toEqual([
			{
				title: "Ray Kim",
				body: "message 3",
				eventId: chatAlertEventId(alert(3)),
				opens: { organization: "studio", conversation: "dm-ray", seq: 3 },
			},
			{
				title: "Ray Kim in #design",
				body: "message 5",
				eventId: 'team:["studio","design",5]',
				opens: { organization: "studio", conversation: "design", seq: 5 },
			},
			{
				title: "Ray Kim",
				body: "Sent you a message",
				eventId: chatAlertEventId(alert(6)),
				opens: { organization: "studio", conversation: "dm-ray", seq: 6 },
			},
		]);
		expect(
			chatAlertNotices([alert(7, { reason: "mention", preview: "" })])[0].body,
		).toBe("Mentioned you");
	});

	it("sends one summary for more than three", () => {
		const four = [
			alert(3),
			alert(4),
			alert(5, { conversation: "design" }),
			alert(6),
		];
		expect(chatAlertNotices(four)).toEqual([
			{
				title: "New messages",
				body: "4 new messages in 2 conversations",
				eventId: 'team-summary:["studio","dm-ray",6]',
				opens: { organization: "studio", conversation: "dm-ray", seq: 6 },
			},
		]);
	});

	it("shows a summary about one conversation as its newest message, and how many more", () => {
		const inDm = [alert(3), alert(4), alert(5), alert(6)];
		expect(chatAlertNotices(inDm)).toEqual([
			{
				title: "Ray Kim",
				body: "message 6\n3 more",
				eventId: 'team-summary:["studio","dm-ray",6]',
				opens: { organization: "studio", conversation: "dm-ray", seq: 6 },
			},
		]);
		const mentions = [3, 4, 5, 6].map((seq) =>
			alert(seq, {
				conversation: "design",
				reason: "mention",
				channel: "design",
				sender: seq % 2 ? "Ray Kim" : "Mina",
			}),
		);
		// Titled as the newest message alone would be: by who wrote it, where.
		expect(chatAlertNotices(mentions)[0]).toMatchObject({
			title: "Mina in #design",
			body: "message 6\n3 more",
		});
		// A newest message with no words reads as what it is.
		expect(
			chatAlertNotices([...inDm.slice(0, 3), alert(6, { preview: "" })])[0].body,
		).toBe("Sent you a message\n3 more");
		// One whose author was named last is still the oldest message.
		expect(chatAlertNotices([alert(4), alert(5), alert(6), alert(3)])).toEqual([
			{
				title: "Ray Kim",
				body: "message 6\n3 more",
				eventId: 'team-summary:["studio","dm-ray",6]',
				opens: { organization: "studio", conversation: "dm-ray", seq: 6 },
			},
		]);
	});

	it("opens a reply in its thread, and a summary at its conversation's top level", () => {
		expect(chatAlertNotices([alert(8, { thread: 3 })])[0].opens).toEqual({
			organization: "studio",
			conversation: "dm-ray",
			seq: 8,
			thread: 3,
		});
		const replies = [4, 5, 6, 7].map((seq) => alert(seq, { thread: 3 }));
		expect(chatAlertNotices(replies)[0].opens).toEqual({
			organization: "studio",
			conversation: "dm-ray",
			seq: 7,
		});
	});

	it("names each message by its organization, conversation and number", () => {
		expect(
			chatAlertEventId({ organization: "a:b", conversation: "c", seq: 1 }),
		).not.toBe(
			chatAlertEventId({ organization: "a", conversation: "b:c", seq: 1 }),
		);
	});
});
