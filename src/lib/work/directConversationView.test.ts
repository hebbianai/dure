import { describe, expect, it } from "vitest";
import type { TeamChannelsSnapshot, TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import { type AppAgent, grantedBetweenTwo, newAfter, withAppAgents } from "@/lib/work/directConversationView";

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

	it("gives an agent the provider and the title the app knows it by", () => {
		const agent: TeamPrincipal = { kind: "agent", id: "p-a", name: "a", handle: "a", owner: "me", agentId: "a" };
		const told: TeamPrincipal = { ...agent, id: "p-b", name: "b", agentId: "b", provider: "codex" };
		const unknown: TeamPrincipal = { ...agent, id: "p-c", name: "started-as-c", agentId: "c" };
		const snapshot = {
			directory: new Map([
				["p-a", agent],
				["p-b", told],
				["p-c", unknown],
			]),
		} as unknown as TeamChannelsSnapshot;
		const shown = withAppAgents(
			snapshot,
			new Map<string, AppAgent>([
				["a", { provider: "claude", title: "Renamed in the app" }],
				["b", { provider: "claude", title: "b" }],
			]),
		);
		expect(shown.directory.get("p-a")).toMatchObject({ provider: "claude", name: "Renamed in the app", handle: "a" });
		expect(shown.directory.get("p-b")).toMatchObject({ provider: "codex", name: "b" });
		// Unknown to the app: the backend's name, and no provider.
		const kept = shown.directory.get("p-c");
		expect(kept).toMatchObject({ name: "started-as-c" });
		expect(kept).not.toHaveProperty("provider");
		expect(withAppAgents(snapshot, new Map())).toBe(snapshot);
		// Nothing to change: the same snapshot.
		const same = withAppAgents(snapshot, new Map([["b", { provider: "claude", title: "b" }]]));
		expect(same).toBe(snapshot);
	});
});
