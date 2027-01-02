import { describe, expect, it } from "vitest";
import type { TeamWaitingJoin } from "@/lib/team/flows/flowsModel";
import {
	WORKSPACE_ACTIONS,
	createClientId,
	membersInOrder,
	standingQuestion,
	workspaceControls,
	workspaceSettingsRows,
	formatJoinCode,
	inviteChannels,
	invitesInOrder,
	joinNeedsPerson,
	joinStatusKey,
	waitingInOrder,
} from "@/lib/team/flows/workspaceFlows";
import { conversationKey, type TeamListedConversation } from "@/lib/team/teamModel";
import { noticeKey } from "@/lib/team/teamNotices";

function listed(
	id: string,
	kind: "channel" | "dm",
	granted: readonly string[],
	name = id,
): TeamListedConversation {
	return {
		key: conversationKey("o", id),
		conversation: { id, kind, visibility: "open", name, lastSeq: 0 },
		lastReadSeq: 0,
		unread: 0,
		mentions: 0,
		granted,
	};
}

function waiting(
	principal: string,
	stage: TeamWaitingJoin["stage"],
	expiresAtMs: number,
): TeamWaitingJoin {
	return {
		principal,
		displayName: principal,
		handle: principal,
		role: "member",
		stage,
		looksLike: [],
		expiresAtMs,
	};
}

describe("formatJoinCode", () => {
	it("writes six digits as two groups of three, the way they are read out", () => {
		expect(formatJoinCode("195113")).toBe("195 113");
		expect(formatJoinCode("000042")).toBe("000 042");
	});

	it("leaves anything else as it came, so a broken code is never dressed up as one", () => {
		expect(formatJoinCode("19511")).toBe("19511");
		expect(formatJoinCode("19511x")).toBe("19511x");
	});
});

describe("createClientId", () => {
	const mint = () => "new";
	it("keeps the last id for the same draft, so a retry names the same workspace", () => {
		const last = { name: "Harbor", displayName: "Mina", clientId: "first" };
		expect(
			createClientId(last, { name: "Harbor", displayName: "Mina" }, mint),
		).toBe("first");
	});

	it("makes a new id for a changed draft or a first send: that is another request", () => {
		const last = { name: "Harbor", displayName: "Mina", clientId: "first" };
		expect(
			createClientId(last, { name: "Harbour", displayName: "Mina" }, mint),
		).toBe("new");
		expect(
			createClientId(last, { name: "Harbor", displayName: "Mina K" }, mint),
		).toBe("new");
		expect(
			createClientId(last, { ...last, agentQuestions: true }, mint),
		).toBe("new");
		expect(
			createClientId(undefined, { name: "Harbor", displayName: "Mina" }, mint),
		).toBe("new");
	});
});

describe("inviteChannels", () => {
	it("offers the channels the inviter can add a person to or join, by name, and never a direct conversation", () => {
		const offered = inviteChannels([
			listed("c-z", "channel", ["conversation.member.add"], "zeta"),
			listed("c-a", "channel", ["conversation.join"], "alpha"),
			listed(
				"c-read",
				"channel",
				["conversation.read", "message.post"],
				"read-only",
			),
			listed("d-1", "dm", ["conversation.member.add", "conversation.join"]),
		]);
		expect(offered.map((each) => each.conversation.id)).toEqual(["c-a", "c-z"]);
	});
});

describe("lists", () => {
	it("puts joins ready to admit first, then by the invite that ends soonest", () => {
		const order = waitingInOrder([
			waiting("answering-soon", "answered", 1),
			waiting("ready-late", "ready", 9),
			waiting("ready-soon", "ready", 2),
		]);
		expect(order.map((each) => each.principal)).toEqual([
			"ready-soon",
			"ready-late",
			"answering-soon",
		]);
	});

	it("lists open invites by the one that ends soonest", () => {
		const order = invitesInOrder([
			{ key: "b", role: "member", conversations: [], expiresAtMs: 9 },
			{ key: "a", role: "owner", conversations: [], expiresAtMs: 3 },
		]);
		expect(order.map((each) => each.key)).toEqual(["a", "b"]);
	});
});

describe("a join's line", () => {
	it("asks for the person only while there is a number for them to read out", () => {
		const code = { stage: "code", code: "195113", admitted: false } as const;
		expect(joinNeedsPerson({ ...code, matched: false })).toBe(true);
		expect(joinNeedsPerson({ ...code, matched: true })).toBe(false);
		expect(joinNeedsPerson({ stage: "waiting" })).toBe(false);
		expect(joinStatusKey({ ...code, matched: false })).toBe(
			"team.flows.join.status.code",
		);
		expect(joinStatusKey({ ...code, matched: true })).toBe(
			"team.flows.join.status.admitting",
		);
		expect(joinStatusKey({ stage: "ended", reason: "join_refused" })).toBe(
			"team.flows.join.status.ended",
		);
	});
});

describe("the flows' reasons", () => {
	it("says each refusal and app reason of the contract in words of its own", () => {
		const reasons = [
			"presence.cancelled",
			"presence.failed",
			"presence.unavailable",
			"presence.unbound",
			"link.malformed",
			"link.newer",
			"link.held",
			"link.spent",
			"link.expired",
			"invite_used",
			"invite_expired",
			"join_refused",
			"join.mismatch",
			"join.silent",
			"join.cancelled",
			"commitment_mismatch",
			"key_in_use",
			"display_name.digits",
			"display_name.long",
			"invalid_invite.role",
			"invalid_invite.conversations",
			"organization.invites",
			"frozen",
			"feature_missing",
			"hosting.backend",
			"hosting.update",
			"hosting.platform",
		];
		for (const reason of reasons)
			expect(noticeKey(reason), reason).not.toBe(
				noticeKey("an.unknown.reason"),
			);
	});
});

describe("Settings → Workspaces", () => {
	const ws = (
		id: string,
		name: string,
		role: "owner" | "member",
		manages = true,
	) => ({
		id,
		name,
		role,
		manages,
		members: [],
	});
	const hosted = (
		id: string,
		name: string,
		state: "active" | "frozen",
		created = true,
	) => ({
		id,
		name,
		state,
		created,
	});

	it("lists joined workspaces by name with their hosting, then hosted ones this app is not in", () => {
		const rows = workspaceSettingsRows(
			[ws("b", "Beta", "member"), ws("a", "Alpha", "owner")],
			[hosted("z", "Zulu", "active", false), hosted("a", "Alpha", "frozen")],
		);
		expect(
			rows.map((row) => [row.id, row.joined !== undefined, row.hosted?.state]),
		).toEqual([
			["a", true, "frozen"],
			["b", true, undefined],
			["z", false, "active"],
		]);
	});

	it("offers management only to an owner whose keys this app signs with, and hosting to the host", () => {
		const [owner] = workspaceSettingsRows(
			[ws("a", "A", "owner")],
			[hosted("a", "A", "frozen")],
		);
		// Frozen: nothing is taken but unfreezing and deleting it (11).
		expect(workspaceControls(owner)).toMatchObject({
			removeMembers: false,
			leave: false,
			freeze: false,
			unfreeze: true,
			delete: true,
			stranger: false,
		});
		const [active] = workspaceSettingsRows(
			[ws("a", "A", "owner")],
			[hosted("a", "A", "active")],
		);
		expect(workspaceControls(active)).toMatchObject({
			removeMembers: true,
			freeze: true,
			unfreeze: false,
		});
		const [unbound] = workspaceSettingsRows(
			[ws("a", "A", "owner", false)],
			[hosted("a", "A", "frozen")],
		);
		expect(workspaceControls(unbound)).toMatchObject({
			removeMembers: false,
			unfreeze: false,
			delete: true,
		});
		const [stranger] = workspaceSettingsRows(
			[],
			[hosted("z", "Z", "active", false)],
		);
		expect(workspaceControls(stranger)).toMatchObject({
			leave: false,
			freeze: true,
			stranger: true,
		});
	});

	it("offers to forget a workspace here only once this device can't manage it", () => {
		const [managed] = workspaceSettingsRows([ws("a", "A", "member")], []);
		expect(workspaceControls(managed).forget).toBe(false);
		const [stranded] = workspaceSettingsRows(
			[{ ...ws("a", "A", "member"), stranded: { because: "hosted_elsewhere" } }],
			[],
		);
		expect(workspaceControls(stranded).forget).toBe(true);
		// One this computer hosts and nothing here holds: deleted, not forgotten.
		const [hostedOnly] = workspaceSettingsRows([], [hosted("z", "Z", "active")]);
		expect(workspaceControls(hostedOnly).forget).toBe(false);
	});

	it("offers neither Leave nor the only-owner note before the workspace's people are read", () => {
		const [unread] = workspaceSettingsRows(
			[{ ...ws("a", "A", "member"), members: [] }],
			[],
		);
		expect(workspaceControls(unread)).toMatchObject({
			leave: false,
			soleOwner: false,
			inviteOwner: false,
		});
	});

	it("never offers Leave to the only owner, and says why", () => {
		const owner = {
			principal: "me",
			displayName: "Me",
			handle: "me",
			role: "owner" as const,
			you: true,
		};
		const sole = { ...ws("a", "A", "owner"), members: [owner] };
		const [row] = workspaceSettingsRows([sole], []);
		expect(workspaceControls(row)).toMatchObject({
			leave: false,
			soleOwner: true,
		});
		const two = {
			...sole,
			members: [owner, { ...owner, principal: "lee", you: false }],
		};
		const [shared] = workspaceSettingsRows([two], []);
		expect(workspaceControls(shared)).toMatchObject({
			leave: true,
			soleOwner: false,
		});
	});

	it("drops a question once what it asks is no longer offered", () => {
		const me = {
			principal: "me",
			displayName: "Me",
			handle: "me",
			role: "owner" as const,
			you: true,
		};
		const theo = {
			principal: "theo",
			displayName: "Theo",
			handle: "theo",
			role: "member" as const,
			you: false,
		};
		const workspace = {
			...ws("a", "A", "owner"),
			members: [me, { ...me, principal: "lee", you: false }, theo],
		};
		const [row] = workspaceSettingsRows(
			[workspace],
			[hosted("a", "A", "active")],
		);
		const remove = { remove: theo };
		const freeze = { action: WORKSPACE_ACTIONS[1] };
		expect(standingQuestion(row, remove)).toBe(remove);
		expect(standingQuestion(row, freeze)).toBe(freeze);
		const [frozen] = workspaceSettingsRows(
			[workspace],
			[hosted("a", "A", "frozen")],
		);
		expect(standingQuestion(frozen, freeze)).toBeUndefined();
		expect(standingQuestion(frozen, remove)).toBeUndefined();
		const [gone] = workspaceSettingsRows(
			[{ ...workspace, members: [me] }],
			[hosted("a", "A", "active")],
		);
		expect(standingQuestion(gone, remove)).toBeUndefined();
		const [unbound] = workspaceSettingsRows(
			[{ ...workspace, manages: false }],
			[],
		);
		expect(standingQuestion(unbound, remove)).toBeUndefined();
	});

	it("orders members with this person first, then owners, members and viewers by name", () => {
		const order = membersInOrder([
			{
				principal: "v",
				displayName: "Vee",
				handle: "v",
				role: "viewer",
				you: false,
			},
			{
				principal: "m",
				displayName: "Em",
				handle: "m",
				role: "member",
				you: false,
			},
			{
				principal: "o",
				displayName: "Oh",
				handle: "o",
				role: "owner",
				you: false,
			},
			{
				principal: "y",
				displayName: "Zed",
				handle: "y",
				role: "member",
				you: true,
			},
		]);
		expect(order.map((each) => each.principal)).toEqual(["y", "o", "m", "v"]);
	});
});
