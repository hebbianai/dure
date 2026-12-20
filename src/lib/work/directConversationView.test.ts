import { describe, expect, it } from "vitest";
import type { TeamChannelsSnapshot, TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import { grantedBetweenTwo, newAfter, withProviders } from "@/lib/work/directConversationView";

const message = (seq: number, author: string): TeamMessage => ({
	id: `m${seq}`,
	conversation: "dm-1",
	seq,
	author,
	body: "words",
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: seq,
	replies: 0,
});

describe("a conversation between the person and one agent", () => {
	it("offers no @ and no thread", () => {
		expect(grantedBetweenTwo(["message.post", "thread.reply", "mention.agent", "mention.person", "file.upload"])).toEqual([
			"message.post",
			"file.upload",
		]);
	});

	it("moves the new line past what the person wrote since it opened", () => {
		const messages = [message(1, "agent"), message(2, "agent"), message(3, "me"), message(4, "agent")];
		expect(newAfter(1, messages, "me")).toBe(3);
		expect(newAfter(1, messages.slice(0, 2), "me")).toBe(1);
		expect(newAfter(4, messages, "me")).toBe(4);
	});

	it("gives an agent the provider the app knows it by", () => {
		const agent: TeamPrincipal = { kind: "agent", id: "p-a", name: "a", handle: "a", owner: "me", agentId: "a" };
		const told: TeamPrincipal = { ...agent, id: "p-b", agentId: "b", provider: "codex" };
		const unknown: TeamPrincipal = { ...agent, id: "p-c", agentId: "c" };
		const snapshot = {
			directory: new Map([
				["p-a", agent],
				["p-b", told],
				["p-c", unknown],
			]),
		} as unknown as TeamChannelsSnapshot;
		const shown = withProviders(
			snapshot,
			new Map([
				["a", "claude"],
				["b", "claude"],
			] as const),
		);
		expect(shown.directory.get("p-a")).toMatchObject({ provider: "claude" });
		expect(shown.directory.get("p-b")).toMatchObject({ provider: "codex" });
		expect(shown.directory.get("p-c")?.kind === "agent" && shown.directory.get("p-c")).not.toHaveProperty(
			"provider",
		);
		expect(withProviders(snapshot, new Map())).toBe(snapshot);
	});
});
