import { describe, expect, it } from "vitest";
import type { TeamChannelsSnapshot, TeamPrincipal } from "@/lib/team/teamModel";
import { type AppAgent, grantedBetweenTwo, withAnswers, withAppAgents } from "@/lib/work/directConversationView";

describe("a conversation between the person and one agent", () => {
	it("offers no @ and no thread", () => {
		expect(grantedBetweenTwo(["message.post", "thread.reply", "mention.agent", "mention.person", "file.upload"])).toEqual([
			"message.post",
			"file.upload",
		]);
	});

	it("says of a backend that keeps answers that one message can be replied to there", () => {
		const snapshot = { organizations: [{ id: "o", granted: [] }] } as unknown as TeamChannelsSnapshot;
		expect(withAnswers(snapshot, true).organizations).toEqual([{ id: "o", granted: [], answers: true }]);
		expect(withAnswers(snapshot, false)).toBe(snapshot);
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
