import { describe, expect, it } from "vitest";
import {
	canCopyMessage,
	composerControls,
	messageControls,
	NO_MESSAGE_CONTROLS,
	organizationControls,
} from "@/lib/team/grantedControls";
import type { TeamMessage } from "@/lib/team/teamModel";

// What the core grants on a conversation: never `message.edit_own` or
// `message.delete_own`, which it grants on the message.
const ALL = [
	"message.post",
	"thread.reply",
	"reaction.add",
	"mention.person",
	"mention.agent",
	"file.upload",
];

/** A channel, where the reader is no owner. */
const CHANNEL = { channel: true, organizationGranted: ["organization.read"] };

const message = (extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: "m1",
	conversation: "c1",
	seq: 1,
	author: "mina",
	body: "hi",
	mentions: [],
	clientId: "x",
	createdAtMs: 0,
	replies: 0,
	...extra,
});

describe("messageControls", () => {
	it("offers edit and delete on one's own live message only", () => {
		expect(messageControls(ALL, message(), "mina", false, CHANNEL)).toEqual({
			react: true,
			answer: false,
			reply: true,
			copy: true,
			edit: true,
			remove: true,
			takeDown: false,
		});
		expect(messageControls(ALL, message(), "ray", false, CHANNEL)).toMatchObject({
			edit: false,
			remove: false,
		});
		expect(
			messageControls(ALL, message({ deletedAtMs: 1, body: "" }), "mina", false, CHANNEL),
		).toEqual(NO_MESSAGE_CONTROLS);
	});

	it("offers to copy any live message that has words, whatever the host grants", () => {
		const copies = (extra: Partial<TeamMessage>) => messageControls([], message(extra), "ray", false, CHANNEL).copy;
		expect(copies({})).toBe(true);
		// Files alone.
		expect(copies({ body: " " })).toBe(false);
		expect(copies({ deletedAtMs: 1, body: "" })).toBe(false);
		expect(copies({ shownAs: "removed" })).toBe(false);
		// Secret cards and unedited sent secrets never offer Copy (#4837).
		const secret = { kind: "secret", label: "NPM token", name: "NPM_TOKEN", command: "npm publish", folder: "/app" } as const;
		expect(copies({ ask: { state: "open", response: secret } })).toBe(false);
		expect(copies({ ask: { state: "answered", response: { kind: "secretElsewhere" } } })).toBe(false);
		expect(copies({ clientId: `offer-${"a".repeat(32)}` })).toBe(false);
		expect(canCopyMessage(message({ clientId: `offer-${"a".repeat(32)}`, editedAtMs: 10 }))).toBe(true);
	});

	it("keeps a question and a chosen answer as they were sent, and an answer in words editable", () => {
		const edits = (extra: Partial<TeamMessage>) => messageControls(ALL, message(extra), "mina", false, CHANNEL).edit;
		expect(edits({ ask: { state: "open" } })).toBe(false);
		expect(edits({ answers: { seq: 1, value: { kind: "select", optionIds: ["o1"] } } })).toBe(false);
		expect(edits({ answers: { seq: 1 } })).toBe(true);
	});

	it("offers a reply to one message where the host keeps which one, in a direct conversation that is written in", () => {
		const DIRECT = { channel: false, organizationGranted: [], answers: true };
		const answers = (place: Parameters<typeof messageControls>[4], extra: Partial<TeamMessage> = {}, granted = ALL) =>
			messageControls(granted, message(extra), "mina", false, place).answer;
		// One's own and the other's alike.
		expect(answers(DIRECT)).toBe(true);
		expect(answers(DIRECT, { author: "theo" })).toBe(true);
		expect(answers({ ...DIRECT, answers: false })).toBe(false);
		expect(answers(CHANNEL)).toBe(false);
		expect(answers({ ...DIRECT, closed: true })).toBe(false);
		expect(answers(DIRECT, { deletedAtMs: 1, body: "" })).toBe(false);
		expect(answers(DIRECT, {}, ["reaction.add"])).toBe(false);
		// A card asking for a password, key or code never offers Reply, whatever its state (#4837).
		const secret = { kind: "secret", label: "NPM token", name: "NPM_TOKEN", command: "npm publish", folder: "/app" } as const;
		for (const state of ["open", "answered", "withdrawn", "passed", "unknown"] as const) {
			expect(answers(DIRECT, { ask: { state, response: secret } })).toBe(false);
			expect(answers(DIRECT, { ask: { state, response: { kind: "secretElsewhere" } } })).toBe(false);
		}
	});

	it("shows nothing the host did not grant", () => {
		expect(messageControls([], message(), "mina", false, CHANNEL)).toEqual({ ...NO_MESSAGE_CONTROLS, copy: true });
	});

	it("offers an owner to take someone else's live message down in a channel only", () => {
		// As a real host grants it: the organization's moderation and its
		// management, and membership of the channel; never message.moderate
		// on the channel itself.
		const owner = {
			channel: true,
			organizationGranted: ["organization.manage", "conversation.moderate"],
		};
		const takesDown = (
			granted: readonly string[],
			viewer: string,
			place: typeof owner,
			extra: Partial<TeamMessage> = {},
		) => messageControls(granted, message(extra), viewer, false, place).takeDown;
		expect(takesDown(ALL, "ray", owner)).toBe(true);
		// One's own goes by delete; a gone message, a direct conversation, not a
		// member of the channel, or no owner's say: no take-down.
		expect(takesDown(ALL, "mina", owner)).toBe(false);
		expect(takesDown(ALL, "ray", owner, { deletedAtMs: 1, body: "" })).toBe(false);
		expect(takesDown(ALL, "ray", { ...owner, channel: false })).toBe(false);
		expect(takesDown(["conversation.read", "conversation.join"], "ray", owner)).toBe(false);
		expect(takesDown(ALL, "ray", { ...owner, organizationGranted: ["organization.manage"] })).toBe(false);
		expect(takesDown(ALL, "ray", CHANNEL)).toBe(false);
	});

	it("starts no thread inside a thread", () => {
		expect(messageControls(ALL, message(), "mina", true, CHANNEL).reply).toBe(false);
		expect(messageControls(ALL, message({ threadRoot: 1 }), "mina", false, CHANNEL).reply).toBe(false);
	});
});

describe("composerControls", () => {
	it("writes at the top level with post and in a thread with reply", () => {
		expect(composerControls(["thread.reply"], false).write).toBe(false);
		expect(composerControls(["thread.reply"], true).write).toBe(true);
		expect(composerControls(ALL, false)).toEqual({
			write: true,
			mentionPeople: true,
			mentionAgents: true,
			upload: true,
		});
	});
});

describe("organizationControls", () => {
	it("offers to start a channel or a direct message only where granted", () => {
		expect(organizationControls(["organization.read"])).toEqual({
			createChannel: false,
			openDirectMessage: false,
			invite: false,
		});
		expect(organizationControls(["conversation.create", "dm.open"])).toEqual({
			createChannel: true,
			openDirectMessage: true,
			invite: false,
		});
	});

	it("offers an invite only where the host grants it, which it does an owner on a device that may manage", () => {
		expect(organizationControls(["organization.read", "member.invite"]).invite).toBe(true);
	});
});
