import { describe, expect, it } from "vitest";
import {
	createShownRetention,
	releaseShown,
	retainedShownKeys,
	retainShown,
	withoutEvictedConversations,
	withoutEvictedThreads,
} from "@/lib/team/client/shownRetention";
import { emptyWorkspace } from "@/lib/team/client/workspaceState";

describe("shownRetention", () => {
	it("never evicts actively shown keys and caps only released keys in LRU order", () => {
		const retention = createShownRetention<string>();
		// Keep "pinned" active (held by two views, then one).
		retainShown(retention, "pinned");
		retainShown(retention, "pinned");
		expect(releaseShown(retention, "pinned", 3)).toEqual([]);
		expect(retention.active.get("pinned")).toBe(1);

		// Open and close 4 other keys past the released cap of 3.
		for (const key of ["a", "b", "c", "d"]) {
			retainShown(retention, key);
			const evicted = releaseShown(retention, key, 3);
			expect(evicted).toEqual(key === "d" ? ["a"] : []);
		}
		// Re-opening "b" removes it from released; closing moves it to most recent.
		retainShown(retention, "b");
		expect(retention.released.has("b")).toBe(false);
		expect(releaseShown(retention, "b", 3)).toEqual([]);
		retainShown(retention, "e");
		expect(releaseShown(retention, "e", 3)).toEqual(["c"]);

		expect(retainedShownKeys(retention)).toEqual(["pinned", "d", "b", "e"]);
	});

	it("drops evicted timelines and member pages while preserving listed metadata and grants", () => {
		const ws = emptyWorkspace({
			id: "org-1",
			name: "Org",
			self: "prn-me",
			kind: "personal",
		} as never);
		const populated = {
			...ws,
			listed: new Map([["cnv-1", { id: "cnv-1" } as never]]),
			conversationGrants: new Map([["cnv-1", ["read"]]]),
			timelines: new Map([
				["cnv-1", { messages: [], older: false, atLatest: true }],
				["cnv-2", { messages: [], older: false, atLatest: true }],
			]),
			members: new Map([
				["cnv-1", ["prn-me"]],
				["cnv-2", ["prn-me"]],
			]),
			moreMembers: new Map([["cnv-1", "prn-next"]]),
		};

		const next = withoutEvictedConversations(populated, ["cnv-1"]);
		expect(next.timelines.has("cnv-1")).toBe(false);
		expect(next.timelines.has("cnv-2")).toBe(true);
		expect(next.members.has("cnv-1")).toBe(false);
		expect(next.members.has("cnv-2")).toBe(true);
		expect(next.moreMembers.has("cnv-1")).toBe(false);
		// Listed conversation metadata and grants stay authoritative.
		expect(next.listed.has("cnv-1")).toBe(true);
		expect(next.conversationGrants.get("cnv-1")).toEqual(["read"]);
	});

	it("drops evicted thread windows without touching others", () => {
		const ws = emptyWorkspace({
			id: "org-1",
			name: "Org",
			self: "prn-me",
			kind: "personal",
		} as never);
		const populated = {
			...ws,
			threads: new Map([
				["cnv-1\u00001", { messages: [], older: false, atLatest: true }],
				["cnv-1\u00002", { messages: [], older: false, atLatest: true }],
			]),
		};
		const next = withoutEvictedThreads(populated, ["cnv-1\u00001"]);
		expect(next.threads.has("cnv-1\u00001")).toBe(false);
		expect(next.threads.has("cnv-1\u00002")).toBe(true);
	});
});
