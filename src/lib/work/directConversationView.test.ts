import { describe, expect, it } from "vitest";
import type { TeamChannelsSnapshot, TeamPrincipal } from "@/lib/team/teamModel";
import {
	type AppAgent,
	grantedBetweenTwo,
	withBackend,
	withAppAgents,
	withParties,
} from "@/lib/work/directConversationView";

describe("a conversation between the person and one agent", () => {
	it("offers no @ and no thread", () => {
		expect(grantedBetweenTwo(["message.post", "thread.reply", "mention.agent", "mention.person", "file.upload"])).toEqual([
			"message.post",
			"file.upload",
		]);
	});

	it("says of a backend that keeps answers that one message can be replied to there, and names its server", () => {
		const snapshot = { organizations: [{ id: "o", granted: [] }] } as unknown as TeamChannelsSnapshot;
		expect(withBackend(snapshot, { answers: true }).organizations).toEqual([{ id: "o", granted: [], answers: true }]);
		expect(withBackend(snapshot, { answers: true, server: "Build server" }).organizations).toEqual([
			{ id: "o", granted: [], answers: true, server: "Build server" },
		]);
		expect(withBackend(snapshot, { answers: false })).toBe(snapshot);
	});

	it("names the agent of a conversation that began after the people were read", () => {
		const me: TeamPrincipal = { kind: "person", id: "p-me", name: "Me", handle: "me", role: "owner" };
		const held: TeamPrincipal = { kind: "agent", id: "p-a", name: "a", handle: "a", owner: "p-me", agentId: "a" };
		const snapshot = {
			viewer: "p-me",
			directory: new Map<string, TeamPrincipal>([
				["p-me", me],
				["p-a", held],
			]),
		} as unknown as TeamChannelsSnapshot;
		const named = withParties(snapshot, [
			{ principal: "p-a", kind: "agent", agentId: "a", name: "Its name on the backend" },
			{ principal: "p-new", kind: "agent", agentId: "new", name: "Marketing Lead", here: true },
			{ principal: "p-unnamed", kind: "agent", agentId: "unnamed-id", provider: "claude" },
			{ principal: "p-me", kind: "person" },
			{ principal: "p-what", kind: "unknown", name: "What" },
			{ principal: "p-bare", kind: "agent" },
		]);
		expect(named.directory.get("p-new")).toEqual({
			kind: "agent",
			id: "p-new",
			name: "Marketing Lead",
			handle: "marketing-lead",
			owner: "p-me",
			agentId: "new",
		});
		// Its id on the backend, where the backend names it by nothing else.
		expect(named.directory.get("p-unnamed")).toMatchObject({ name: "unnamed-id", agentId: "unnamed-id", provider: "claude" });
		// The list has a newer name for the same agent. Keep its identity and handle.
		expect(named.directory.get("p-a")).toEqual({ ...held, name: "Its name on the backend" });
		expect(snapshot.directory.get("p-a")).toBe(held);
		expect(held.name).toBe("a");
		expect(named.directory.get("p-me")).toBe(me);
		// Nothing says who these are.
		expect(named.directory.has("p-what")).toBe(false);
		expect(named.directory.has("p-bare")).toBe(false);
		expect(snapshot.directory.size).toBe(2);
		// The app's title and provider follow, as for any agent it lists.
		const shown = withAppAgents(named, new Map([["new", { provider: "antigravity", title: "marketing-lead" }]]));
		expect(shown.directory.get("p-new")).toMatchObject({ name: "marketing-lead", provider: "antigravity" });
		// Nobody missing: the same snapshot.
		expect(withParties(snapshot, [{ principal: "p-a", kind: "agent", agentId: "a", name: "a" }])).toBe(snapshot);
		expect(withParties(snapshot, [])).toBe(snapshot);
	});

	it("fills a missing agent link from the same principal without replacing known identities", () => {
		const held: TeamPrincipal = { kind: "agent", id: "p-a", name: " ", handle: "editor", owner: "me" };
		const other: TeamPrincipal = { ...held, id: "p-b", name: "Other", agentId: "b" };
		const me: TeamPrincipal = { kind: "person", id: "me", name: "Me", handle: "me" };
		const snapshot = {
			viewer: "me",
			directory: new Map<string, TeamPrincipal>([["p-a", held], ["p-b", other], ["me", me]]),
		} as unknown as TeamChannelsSnapshot;
		const named = withParties(snapshot, ["p-a", "p-b", "me"].map((principal) => ({
			principal, kind: "agent", name: "Story editor", agentId: "a",
		})));
		expect(named.directory.get("p-a")).toEqual({ ...held, name: "Story editor", agentId: "a" });
		const shown = withAppAgents(named, new Map([["a", { provider: "codex", title: "Editor" }]]));
		expect(shown.directory.get("p-a")).toMatchObject({ name: "Editor", provider: "codex" });
		expect(shown.directory.get("p-b")).toBe(other);
		expect(shown.directory.get("me")).toBe(me);
		expect(snapshot.directory.get("p-a")).toBe(held);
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
