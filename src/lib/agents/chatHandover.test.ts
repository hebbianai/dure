import { describe, expect, it } from "vitest";
import {
	normalizeNativeAgentView,
	normalizePendingChatHandover,
} from "@/lib/agents/chatHandover";

describe("what an agent's record keeps of its View", () => {
	it("reads the observer view a pane remembered", () => {
		expect(normalizeNativeAgentView("conversation")).toBe("conversation");
		expect(normalizeNativeAgentView("terminal")).toBe("terminal");
		expect(normalizeNativeAgentView("chat")).toBeUndefined();
	});

	it("reads a move into Chat this app saved before its backend kept one, to hand it over", () => {
		const saved = {
			schemaVersion: 1,
			requestId: "request-1",
			requestedAtMs: 10,
			baselineSessionId: "session-1",
			baselineTerminalEpoch: null,
			baselineRuntimeRevision: "4",
		};
		expect(
			normalizePendingChatHandover(JSON.parse(JSON.stringify(saved))),
		).toEqual(saved);
		expect(
			normalizePendingChatHandover({ ...saved, requestId: "" }),
		).toBeUndefined();
		expect(
			normalizePendingChatHandover({ ...saved, schemaVersion: 2 }),
		).toBeUndefined();
	});
});
