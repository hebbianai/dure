import { describe, expect, it } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { workPromptRecord, workPromptShown, workRowBox } from "@/lib/work/workRowBox";
import { agentFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";

/** A local terminal agent whose provider's conversation is recorded for the
 * terminal generation `epoch-1`. */
const codex = managedAgentFixture({
	runtimeBinding: managedBindingFixture({
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-1" }),
			schemaVersion: 1,
			sessionId: "session-1",
			workspaceId: "workspace-1",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-1",
		},
	}),
});
const running: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	turnCompletedCount: "3",
};

describe("workRowBox", () => {
	it("is the person's conversation once the agent wrote, else the agent's own work where its provider shows it here", () => {
		expect(workRowBox({ written: true, app: codex }, running)).toBe("conversation");
		expect(workRowBox({ written: false }, undefined)).toBe("conversation");
		expect(workRowBox({ written: false, app: codex }, running)).toBe("agentWork");
		expect(workRowBox({ written: false, app: agentFixture({ provider: "gemini" }) }, undefined)).toBe("writeFirst");
	});
});

describe("workPromptRecord", () => {
	it("is the running conversation the column shows the agent's composer for, also while that composer takes no prompt", () => {
		expect(workPromptRecord(codex, running, "waiting")).toMatchObject({ kind: "live", terminalEpoch: "epoch-1" });
		for (const state of ["working", "blocked", "input", "error"] as const) {
			expect(workPromptRecord(codex, running, state)?.kind).toBe("live");
		}
	});

	it("is none where the column shows the terminal alone, an ended session, or that the provider is signed out", () => {
		// Signed out: the composer's place says so.
		expect(workPromptRecord(codex, running, "signedOut")).toBeUndefined();
		// Ended: its last conversation is only read.
		expect(workPromptRecord(codex, { ...running, lifecycle: "exited" }, "exited")).toBeUndefined();
		expect(workPromptRecord(codex, undefined, "exited")).toBeUndefined();
		// Not reported yet, another terminal generation's, or no recorded
		// conversation: the terminal.
		expect(workPromptRecord(codex, undefined, "unknown")).toBeUndefined();
		expect(workPromptRecord(codex, { ...running, terminalEpoch: "epoch-2" }, "waiting")).toBeUndefined();
		expect(workPromptRecord(managedAgentFixture(), running, "waiting")).toBeUndefined();
	});
});

describe("workPromptShown", () => {
	const page = (more: Partial<{ rows: unknown[]; liveText: unknown[]; hasMore: boolean }> = {}) => ({
		rows: [],
		liveText: [],
		hasMore: false,
		...more,
	});

	it("waits for the first read, then shows the composer only with something of the conversation to show", () => {
		expect(workPromptShown(undefined, false)).toBe("reading");
		expect(workPromptShown(page({ rows: [{}] }), false)).toBe(true);
		expect(workPromptShown(page({ liveText: [{}] }), false)).toBe(true);
		expect(workPromptShown(page({ hasMore: true }), false)).toBe(true);
		// Nothing read of it, it can't be shown, or it can't be read: the terminal.
		expect(workPromptShown(page(), false)).toBe(false);
		expect(workPromptShown(null, false)).toBe(false);
		expect(workPromptShown(undefined, true)).toBe(false);
	});
});
