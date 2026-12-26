import { describe, expect, it } from "vitest";
import {
	touchShown,
	withoutEvictedConversations,
	withoutEvictedThreads,
} from "@/lib/team/client/shownRetention";
import { emptyWorkspace } from "@/lib/team/client/workspaceState";

describe("shownRetention", () => {
	it("evicts least-recently touched keys past the cap and refreshes touched keys", () => {
		const shown = new Set<string>();
		expect(touchShown(shown, "a", 3)).toEqual([]);
		expect(touchShown(shown, "b", 3)).toEqual([]);
		expect(touchShown(shown, "c", 3)).toEqual([]);
		// Touching "a" makes "b" the oldest.
		expect(touchShown(shown, "a", 3)).toEqual([]);
		expect(touchShown(shown, "d", 3)).toEqual(["b"]);
		expect([...shown]).toEqual(["c", "a", "d"]);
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
