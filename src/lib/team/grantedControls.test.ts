import { describe, expect, it } from "vitest";
import {
	composerControls,
	messageControls,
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
		expect(messageControls(ALL, message(), "mina", false)).toEqual({
			react: true,
			reply: true,
			edit: true,
			remove: true,
		});
		expect(messageControls(ALL, message(), "ray", false)).toMatchObject({
			edit: false,
			remove: false,
		});
		expect(
			messageControls(ALL, message({ deletedAtMs: 1, body: "" }), "mina", false),
		).toEqual({ react: false, reply: false, edit: false, remove: false });
	});

	it("shows nothing the host did not grant", () => {
		expect(messageControls([], message(), "mina", false)).toEqual({
			react: false,
			reply: false,
			edit: false,
			remove: false,
		});
	});

	it("starts no thread inside a thread", () => {
		expect(messageControls(ALL, message(), "mina", true).reply).toBe(false);
		expect(messageControls(ALL, message({ threadRoot: 1 }), "mina", false).reply).toBe(false);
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
